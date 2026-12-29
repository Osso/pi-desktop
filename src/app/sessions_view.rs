//! Ctrl+L: every session on every machine as the main body, as `pi -r`
//! lists them, grouped by machine, then by project under each machine.
//! Type to filter; Page Up/Down move by one viewport; Up/Down or a click
//! select; Enter opens; F2 or Ctrl+R renames (Enter saves, Esc cancels); Ctrl+D
//! twice deletes and Ctrl+Shift+A archives an ended session. Esc or Ctrl+L
//! closes. The Archived button or Ctrl+H switches
//! to every machine's archived sessions (`list_archived_sessions`), with
//! the same filter, grouping and keys: Restore restores one
//! (`unarchive_session`), Enter restores and opens it.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

use super::{ChatView, sidebar};
use crate::picker::{UNLOADED_LABEL, age, turn_label, wake_time};
use crate::server::{Host, SessionSummary};

mod render;

actions!(
    pi_sessions,
    [
        RenameSelected,
        DeleteSelected,
        ArchiveSelected,
        ToggleArchived
    ]
);

/// Deeper than the chat context, so Ctrl+D here is not the diff toggle.
pub(super) const SESSIONS_CONTEXT: &str = "PiSessions";

#[cfg(test)]
pub(crate) use super::shortcuts::bind_defaults as bind_keys;

/// One listed session.
#[derive(Debug, PartialEq)]
pub(super) struct Entry {
    pub host: usize,
    pub session_id: String,
    pub label: String,
    pub running: bool,
    muted: bool,
    /// The machine's host id: the first grouping level.
    pub machine: String,
    /// The session's directory: the second grouping level, under the machine.
    pub cwd: String,
    /// Turn status, or age and state for sessions without it.
    pub detail: String,
    turn_busy: Option<bool>,
    /// The machine is not online: its group starts folded.
    pub offline: bool,
}

impl Entry {
    /// Machine and session id: what stays the same while the list refreshes.
    fn key(&self) -> (usize, String) {
        (self.host, self.session_id.clone())
    }

    fn matches_key(&self, key: &(usize, String)) -> bool {
        self.host == key.0 && self.session_id == key.1
    }
}

/// A machine (by host id, `None`) or one of its projects (`Some(cwd)`),
/// which a click on its header folds or unfolds in the sessions list.
pub(super) type Group = (String, Option<String>);

/// Whether `entry`'s machine is folded: an offline machine starts folded,
/// an online one unfolded; a click (an entry in `toggled`) flips it.
fn is_machine_folded(toggled: &HashSet<Group>, entry: &Entry) -> bool {
    if toggled.is_empty() {
        return entry.offline;
    }
    entry.offline != toggled.contains(&(entry.machine.clone(), None))
}

fn is_project_folded(toggled: &HashSet<Group>, entry: &Entry) -> bool {
    !toggled.is_empty() && toggled.contains(&(entry.machine.clone(), Some(entry.cwd.clone())))
}

/// Whether `entry`'s machine or project is folded (projects start unfolded).
fn is_folded(toggled: &HashSet<Group>, entry: &Entry) -> bool {
    is_machine_folded(toggled, entry) || is_project_folded(toggled, entry)
}

/// Keep a flag per scroll item, but look up folding only once per project.
fn folded_flags(entries: &[Entry], toggled: &HashSet<Group>) -> Vec<bool> {
    let mut folded = Vec::with_capacity(entries.len());
    for project in entries.chunk_by(|a, b| a.host == b.host && a.cwd == b.cwd) {
        folded.extend(std::iter::repeat_n(
            is_folded(toggled, &project[0]),
            project.len(),
        ));
    }
    folded
}

/// Scroll one viewport and select the row at the new position. Each
/// scroll child includes any group headers above its session row.
fn page_selection(scroll: &ScrollHandle, items: &[usize], current: usize, down: bool) -> usize {
    let height = scroll.bounds().size.height;
    let distance = if down { height } else { -height };
    let mut offset = scroll.offset();
    offset.y = (offset.y - distance).clamp(-scroll.max_offset().y, px(0.));
    scroll.set_offset(offset);
    let Some(from) = scroll.bounds_for_item(items[current]) else {
        return current;
    };
    let target = from.bottom() + distance;
    if down {
        items
            .partition_point(|&ix| {
                scroll
                    .bounds_for_item(ix)
                    .is_some_and(|b| b.bottom() < target)
            })
            .min(items.len() - 1)
    } else {
        items
            .partition_point(|&ix| {
                scroll
                    .bounds_for_item(ix)
                    .is_some_and(|b| b.bottom() <= target)
            })
            .saturating_sub(1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Removal {
    Delete,
    Archive,
}

/// The selected entry: the session, while the list refreshes (a session
/// starts or is removed), else its place.
#[derive(Debug, Default)]
struct Selection {
    key: Option<(usize, String)>,
    index: usize,
}

impl Selection {
    /// The selected entry's index in `entries`.
    fn index(&self, entries: &[impl std::borrow::Borrow<Entry>]) -> usize {
        let listed = self
            .key
            .as_ref()
            .and_then(|key| entries.iter().position(|e| e.borrow().matches_key(key)));
        listed
            .unwrap_or(self.index)
            .min(entries.len().saturating_sub(1))
    }

    /// Select entry `index` (the last one when past the end).
    fn select(&mut self, entries: &[Entry], index: usize) {
        self.index = index.min(entries.len().saturating_sub(1));
        self.key = entries.get(self.index).map(Entry::key);
    }
}

struct RenameEditor {
    key: (usize, String),
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub(super) struct SessionsView {
    pub(super) filter: Entity<InputState>,
    selected: Selection,
    rename: Option<RenameEditor>,
    /// Session awaiting a second delete action.
    armed: Option<(usize, String)>,
    /// The archived sessions are listed instead of the active ones.
    archived: bool,
    /// Keeps the selected entry in view.
    scroll: ScrollHandle,
    _filter_subscription: Subscription,
}

impl SessionsView {
    /// A new search or inventory starts at its first result, not the previous page.
    fn reset_results(&mut self) {
        self.selected = Selection::default();
        self.armed = None;
        self.scroll.scroll_to_top_of_item(0);
    }
}

/// Every machine's sessions (its archived ones when `archived`) whose
/// label, machine or directory contain every word of `query` (ignoring case).
/// Better session-name matches come first (see [`name_rank`]). Within each rank, order by machine (this
/// computer first, then hub order), then by directory and session start times.
/// Start times never change, so activity does not reorder the list.
fn session_entries(
    hosts: &[Host],
    query: &str,
    now: i64,
    archived: bool,
    attached_turn: Option<crate::server::AttachedTurn>,
) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut entries = Vec::new();
    for ix in crate::server::shown_order(hosts) {
        let host = &hosts[ix];
        let sessions = if archived {
            &host.archived
        } else {
            &host.sessions
        };
        for (session, label) in sorted_matches(sessions, &host.label, &words) {
            let busy = crate::server::session_busy(attached_turn, ix, session);
            let (detail, turn_busy) = session_detail(session, archived, busy, now);
            let rank = name_rank(session.name.as_deref(), &query, &words);
            let entry = Entry {
                host: ix,
                session_id: session.session_id.clone(),
                label,
                running: session.running,
                muted: !archived && session.unloaded,
                machine: host.label.clone(),
                cwd: session.cwd.clone(),
                offline: !host.is_online(),
                detail,
                turn_busy,
            };
            entries.push((rank, entry));
        }
    }
    entries.sort_by_key(|(rank, _)| *rank);
    entries.into_iter().map(|(_, entry)| entry).collect()
}

/// How well a session's own name matches the lowercase `query` (0 is best): it
/// starts with the query, it contains every word, or only the first message,
/// machine or directory completes the match.
fn name_rank(name: Option<&str>, query: &str, words: &[&str]) -> u8 {
    let Some(name) = name.map(str::to_lowercase) else {
        return if words.is_empty() { 0 } else { 2 };
    };
    if name.starts_with(query) {
        0
    } else if words.iter().all(|word| name.contains(word)) {
        1
    } else {
        2
    }
}

/// Order matching sessions within one machine before building their display rows.
fn sorted_matches<'a>(
    sessions: &'a [SessionSummary],
    machine: &str,
    words: &[&str],
) -> Vec<(&'a SessionSummary, String)> {
    let mut matches = Vec::new();
    let mut project_newest: HashMap<&str, &str> = HashMap::new();
    for session in sessions {
        let label = session.label();
        if !words.is_empty() {
            let text = format!("{label} {machine} {}", session.cwd).to_lowercase();
            if !words.iter().all(|word| text.contains(word)) {
                continue;
            }
        }
        let at = super::sidebar::started_at(session);
        let newest = project_newest.entry(&session.cwd).or_default();
        *newest = (*newest).max(at);
        matches.push((session, label));
    }
    matches.sort_by_cached_key(|&(session, _)| {
        let cwd = session.cwd.as_str();
        (
            Reverse(project_newest[cwd]),
            cwd,
            Reverse(super::sidebar::started_at(session)),
        )
    });
    matches
}

fn session_detail(
    session: &SessionSummary,
    archived: bool,
    busy: Option<bool>,
    now: i64,
) -> (String, Option<bool>) {
    let sleeping = session
        .wakes_at_ms()
        .map(|at| format!("Sleeping until {}", wake_time(at, now)));
    let state = match (
        archived,
        session.running,
        session.in_terminal(),
        session.display_turn().zip(busy),
    ) {
        (true, _, _, _) => "archived",
        _ if session.unloaded => sleeping.as_deref().unwrap_or(UNLOADED_LABEL),
        (false, true, false, Some((turn, busy))) => {
            let (label, busy) = turn_label(turn, busy, now);
            return (label, Some(busy));
        }
        (false, true, true, _) => "running in a terminal",
        (false, true, false, _) => "running",
        (false, false, _, _) => "ended",
    };
    (
        format!("{}  ·  {state}", age(session.last_active_seconds(), now)),
        None,
    )
}

/// The last component of `cwd`, or all of it when it has none (`/`).
fn project_name(cwd: &str) -> &str {
    std::path::Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(cwd)
}

impl ChatView {
    /// Ctrl+L: show the session list, or close it when shown.
    pub(super) fn toggle_sessions_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sessions_view().is_some() {
            self.close_sessions_view(window, cx);
            return;
        }
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search sessions"));
        let subscription = cx.subscribe_in(
            &filter,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if let Some(view) = this.sessions_view_mut() {
                        view.reset_results();
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.open_selected_entry(window, cx),
                _ => {}
            },
        );
        filter.update(cx, |input, cx| input.focus(window, cx));
        self.leave_new_session_start();
        self.view = super::View::Sessions(SessionsView {
            filter,
            selected: Selection::default(),
            rename: None,
            armed: None,
            archived: false,
            scroll: ScrollHandle::new(),
            _filter_subscription: subscription,
        });
        cx.notify();
    }

    /// Esc: close Settings, the sessions list (not while renaming: Esc then
    /// ends the rename), the inbox or any other page over the transcript. False
    /// when the transcript is shown.
    pub(super) fn close_body_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.new_session_shown() {
            self.close_new_session_page(window, cx);
            return true;
        }
        if matches!(self.view, super::View::Settings) {
            self.close_settings(cx);
            return true;
        }
        if self.access_requests_shown() {
            self.toggle_access_requests(cx);
            return true;
        }
        if self.logins_shown() {
            self.toggle_logins(cx);
            return true;
        }
        if self.inbox_shown() {
            self.toggle_inbox_view(window, cx);
            return true;
        }
        let Some(view) = self.sessions_view() else {
            let page_shown = !matches!(self.view, super::View::Transcript);
            self.view = super::View::Transcript;
            cx.notify();
            return page_shown;
        };
        if let Some(editor) = &view.rename
            && self
                .selected_entry(cx)
                .is_some_and(|entry| entry.matches_key(&editor.key))
        {
            self.sessions_view_mut().unwrap().rename = None;
            self.focus_sessions_filter(window, cx);
            cx.notify();
        } else {
            self.close_sessions_view(window, cx);
        }
        true
    }

    /// Give the keyboard to the shown sessions list's search field. False
    /// when the list is not shown.
    pub(super) fn focus_sessions_filter(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(view) = self.sessions_view() else {
            return false;
        };
        view.filter.update(cx, |input, cx| input.focus(window, cx));
        true
    }

    fn close_sessions_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view = super::View::Transcript;
        // A dialog that opened meanwhile was hidden under the list: it gets the keyboard.
        if !self.focus_dialog(window, cx) {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// The entries that can be selected: the matching ones outside folded
    /// machines and projects.
    pub(super) fn filtered_entries(&self, cx: &App) -> Vec<Entry> {
        self.visible_entries(cx).map(|(_, entry)| entry).collect()
    }

    /// Retain the original scroll index even when earlier groups are folded.
    fn visible_entries(&self, cx: &App) -> impl Iterator<Item = (usize, Entry)> {
        let entries = self.matching_entries(cx);
        let folded = folded_flags(&entries, &self.toggled_groups);
        entries
            .into_iter()
            .enumerate()
            .filter(move |(ix, _)| !folded[*ix])
    }

    /// Fold or unfold a machine or project.
    fn toggle_group(&mut self, group: Group, cx: &mut Context<Self>) {
        let Some(view) = self.sessions_view_mut() else {
            return;
        };
        view.armed = None;
        if !self.toggled_groups.remove(&group) {
            self.toggled_groups.insert(group);
        }
        cx.notify();
    }

    /// Every entry matching the search, folded ones too (their headers show).
    fn matching_entries(&self, cx: &App) -> Vec<Entry> {
        let Some(view) = self.sessions_view() else {
            return Vec::new();
        };
        session_entries(
            &self.hosts.list,
            &view.filter.read(cx).value(),
            super::sidebar::unix_now(),
            view.archived,
            self.attached_turn(),
        )
    }

    fn archived_shown(&self) -> bool {
        self.sessions_view().is_some_and(|view| view.archived)
    }

    /// The Archived button, Ctrl+H: list the archived sessions (asked again
    /// from every online machine), or the active ones again.
    fn toggle_archived(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.sessions_view_mut() else {
            return;
        };
        view.archived = !view.archived;
        view.reset_results();
        view.rename = None;
        let archived = view.archived;
        self.focus_sessions_filter(window, cx);
        if archived {
            let listed = self.hosts.list_archived_sessions();
            self.after_request(listed, cx);
        }
        cx.notify();
    }

    /// Restore an archived session; `open` opens it once restored.
    fn restore_entry(&mut self, host: usize, session_id: &str, open: bool, cx: &mut Context<Self>) {
        let restored = self.hosts.unarchive_session(host, session_id, open);
        self.after_request(restored, cx);
        cx.notify();
    }

    fn selected_entry(&self, cx: &App) -> Option<Entry> {
        let view = self.sessions_view()?;
        let entries = self.filtered_entries(cx);
        let index = view.selected.index(&entries);
        entries.into_iter().nth(index)
    }

    fn open_selected_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.selected_entry(cx) else {
            return;
        };
        self.open_entry(&entry, window, cx);
    }

    fn open_entry(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let archived = self.archived_shown();
        self.close_sessions_view(window, cx);
        match archived {
            // It opens once restored (HostEvent::Unarchived).
            true => self.restore_entry(entry.host, &entry.session_id, true, cx),
            false => self.select_session_row(entry.host, &entry.session_id, cx),
        }
    }

    /// The sessions list's keys, ahead of every other key handler (the
    /// root's questions form and Esc abort among them): Enter opens the
    /// selected session, Up/Down move the selection. True
    /// when handled.
    pub(super) fn on_sessions_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(view) = self.sessions_view() else {
            return false;
        };
        let m = &keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift {
            return false;
        }
        let editing_name = view
            .rename
            .as_ref()
            .is_some_and(|editor| editor.input.read(cx).focus_handle(cx).is_focused(window));
        match keystroke.key.as_str() {
            // Only a focused rename field owns Enter and the navigation keys.
            "enter" if !editing_name => {
                self.open_selected_entry(window, cx);
                return true;
            }
            "up" | "down" | "pageup" | "pagedown" if !editing_name => {
                self.move_session_selection(&keystroke.key, cx);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn move_session_selection(&mut self, key: &str, cx: &App) {
        let (items, entries): (Vec<_>, Vec<_>) = self.visible_entries(cx).unzip();
        if entries.is_empty() {
            return;
        }
        let Some(view) = self.sessions_view_mut() else {
            return;
        };
        let current = view.selected.index(&entries);
        let next = match key {
            "up" => current.saturating_sub(1),
            "down" => (current + 1).min(entries.len() - 1),
            _ => page_selection(&view.scroll, &items, current, key == "pagedown"),
        };
        view.selected.select(&entries, next);
        view.armed = None;
        view.scroll.scroll_to_item(items[next]);
    }

    /// Pin even the default selection to its session before a refresh can reorder rows.
    fn pin_action_entry(&mut self, drawn: Option<&(usize, String)>, cx: &App) -> Option<Entry> {
        if self.archived_shown() {
            return None;
        }
        let entry = self.selected_entry(cx)?;
        if drawn.is_some_and(|key| !entry.matches_key(key)) {
            return None;
        }
        self.sessions_view_mut()?.selected.key = Some(entry.key());
        Some(entry)
    }

    pub(super) fn rename_from_keyboard(
        &mut self,
        _: &RenameSelected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sessions_view().is_some() {
            self.start_rename(None, window, cx);
            return;
        }
        if !matches!(self.view, super::View::Transcript) || self.session.child.is_some() {
            return;
        }
        if self.picker.is_some() || self.questions.is_some() || self.session.dialog.is_some() {
            return;
        }
        if let Some(selected) = self.session.selected.clone() {
            self.open_rename_dialog(selected.host, selected.session_id, window, cx);
        }
    }

    fn start_rename(
        &mut self,
        drawn: Option<&(usize, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.pin_action_entry(drawn, cx) else {
            return;
        };
        if let Some(editor) = self.sessions_view().and_then(|view| view.rename.as_ref())
            && entry.matches_key(&editor.key)
        {
            editor.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        let input = self.create_rename_input(entry.host, &entry.session_id, window, cx);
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
        if let Some(view) = self.sessions_view_mut() {
            view.armed = None;
            view.rename = Some(RenameEditor {
                key: entry.key(),
                input,
                _subscription: subscription,
            });
        }
        cx.notify();
    }

    fn finish_rename(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.sessions_view_mut() else {
            return;
        };
        let Some(RenameEditor {
            key: (host, session_id),
            ..
        }) = view.rename.take()
        else {
            return;
        };
        view.filter.update(cx, |input, cx| input.focus(window, cx));
        self.rename_session(host, &session_id, name, cx);
    }

    fn remove_selected(
        &mut self,
        removal: Removal,
        drawn: Option<&(usize, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.pin_action_entry(drawn, cx) else {
            return;
        };
        let Some(view) = self.sessions_view_mut() else {
            return;
        };
        // Let the host report running-session refusals without arming a future delete.
        if removal == Removal::Delete
            && !entry.running
            && !view
                .armed
                .as_ref()
                .is_some_and(|key| entry.matches_key(key))
        {
            view.armed = Some(entry.key());
            cx.notify();
            return;
        }
        view.armed = None;
        let removed = match removal {
            Removal::Delete => self.hosts.delete_session(entry.host, &entry.session_id),
            Removal::Archive => self.hosts.archive_session(entry.host, &entry.session_id),
        };
        match removed {
            Ok(()) => self.flush(cx),
            Err(error) => self.session_action_errors.push(error),
        }
        cx.notify();
    }

    /// Session shortcuts must enclose both the header search field and the list body.
    pub(super) fn bind_sessions_actions(body: Div, cx: &mut Context<Self>) -> Div {
        body.key_context(SESSIONS_CONTEXT)
            .on_action(cx.listener(|this, _: &DeleteSelected, _, cx| {
                this.remove_selected(Removal::Delete, None, cx)
            }))
            .on_action(cx.listener(|this, _: &ArchiveSelected, _, cx| {
                this.remove_selected(Removal::Archive, None, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleArchived, window, cx| {
                    this.toggle_archived(window, cx)
                }),
            )
    }
}

#[cfg(test)]
mod tests;
