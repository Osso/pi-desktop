//! Ctrl+L: every session on every machine as the main body, as `pi -r`
//! lists them, grouped by machine, then by project under each machine.
//! Type to filter; Page Up/Down move by one viewport; Up/Down or a click
//! select; Enter opens; Ctrl+R renames (Enter saves, Esc cancels); Ctrl+D
//! deletes and Ctrl+A archives an ended session (each asks for the same
//! key again); Esc or Ctrl+L closes. The Archived button or Ctrl+H switches
//! to every machine's archived sessions (`list_archived_sessions`), with
//! the same filter, grouping and keys: Restore restores one
//! (`unarchive_session`), Enter restores and opens it.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::hosts::Selected;
use super::{ChatView, rpx};
use crate::picker::{age, turn_label, turn_tooltip};
use crate::server::{Host, SessionSummary};
use crate::theme::tokens;

actions!(
    pi_sessions,
    [
        RenameSelected,
        DeleteSelected,
        ArchiveSelected,
        ToggleArchived
    ]
);

/// Left padding of a project header: its folder icon is under the machine name.
const PROJECT_INDENT: f32 = 34.;
/// Left margin of a session row: its dot is under the project name.
const SESSION_INDENT: f32 = 40.;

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
        // The text field's own Ctrl+H (Replace) works only in a searchable editor.
        KeyBinding::new("ctrl-h", ToggleArchived, Some(SESSIONS_CONTEXT)),
        KeyBinding::new("ctrl-h", ToggleArchived, Some("PiSessionsFilter > Input")),
    ]);
}

/// One listed session.
#[derive(Debug, PartialEq)]
pub(super) struct Entry {
    pub host: usize,
    pub session_id: String,
    pub label: String,
    pub running: bool,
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

/// What the next press of a destructive key confirms.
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
    /// A delete or archive asked for once on a session.
    armed: Option<((usize, String), Removal)>,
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
/// label, machine or directory contain every word of `query` (ignoring
/// case), grouped by machine (this computer first, then hub order), then by directory in each
/// machine. The directory with the newest started session is first in its
/// machine, and the newest started session is first in its directory.
/// Start times never change, so activity does not reorder the list.
fn session_entries(
    hosts: &[Host],
    query: &str,
    now: i64,
    archived: bool,
    attached_turn: Option<(&Selected, bool)>,
) -> Vec<Entry> {
    let query = query.to_lowercase();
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
            let local_busy = attached_turn
                .filter(|(open, _)| open.host == ix && open.session_id == session.session_id)
                .map(|(_, busy)| busy);
            let (detail, turn_busy) = session_detail(session, archived, local_busy, now);
            entries.push(Entry {
                host: ix,
                session_id: session.session_id.clone(),
                label,
                running: session.running,
                machine: host.label.clone(),
                cwd: session.cwd.clone(),
                offline: !host.is_online(),
                detail,
                turn_busy,
            });
        }
    }
    entries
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
    local_busy: Option<bool>,
    now: i64,
) -> (String, Option<bool>) {
    let state = match (
        archived,
        session.running,
        session.in_terminal(),
        session.turn,
    ) {
        (false, true, false, Some(turn)) => {
            let (label, busy) = turn_label(turn, local_busy, now);
            return (label, Some(busy));
        }
        (true, _, _, _) => "archived",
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
    /// ends the rename), the inbox or the New session page. False when none
    /// is shown.
    pub(super) fn close_body_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.new_session_shown() {
            self.close_new_session_page(window, cx);
            return true;
        }
        if matches!(self.view, super::View::Settings) {
            self.view = super::View::Transcript;
            cx.notify();
            return true;
        }
        if self.inbox_shown() {
            self.toggle_inbox_view(window, cx);
            return true;
        }
        match self.sessions_view() {
            Some(view) if view.rename.is_none() => {
                self.close_sessions_view(window, cx);
                true
            }
            _ => false,
        }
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
        let mut entries = self.matching_entries(cx);
        entries.retain(|entry| !is_folded(&self.toggled_groups, entry));
        entries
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
            false => self.open_session(entry.host, &entry.session_id, cx),
        }
    }

    /// The sessions list's keys, ahead of every other key handler (the
    /// root's questions form and Esc abort among them): Enter opens the
    /// selected session, Esc ends a rename, Up/Down move the selection. True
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
            "escape" if view.rename.is_some() => {
                let view = self.sessions_view_mut().unwrap();
                view.rename = None;
                view.filter.update(cx, |input, cx| input.focus(window, cx));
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
        let (items, entries): (Vec<_>, Vec<_>) = self
            .matching_entries(cx)
            .into_iter()
            .enumerate()
            .filter(|(_, entry)| !is_folded(&self.toggled_groups, entry))
            .unzip();
        if entries.is_empty() {
            return;
        }
        let view = self.sessions_view_mut().unwrap();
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

    /// Keyboard actions use the current selection. A button also has to match its drawn row.
    fn selected_action_entry(&self, drawn: Option<&(usize, String)>, cx: &App) -> Option<Entry> {
        if self.archived_shown() {
            return None;
        }
        self.selected_entry(cx)
            .filter(|entry| drawn.is_none_or(|key| entry.matches_key(key)))
    }

    fn start_rename(
        &mut self,
        drawn: Option<&(usize, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.selected_action_entry(drawn, cx) else {
            return;
        };
        if let Some(editor) = self.sessions_view().and_then(|view| view.rename.as_ref())
            && entry.matches_key(&editor.key)
        {
            editor.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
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
        let renamed = self.hosts.rename_session(host, &session_id, name);
        self.after_request(renamed, cx);
        cx.notify();
    }

    /// The first press arms a delete or archive of the selected entry; the
    /// same key again does it.
    fn remove_selected(
        &mut self,
        removal: Removal,
        drawn: Option<&(usize, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.selected_action_entry(drawn, cx) else {
            return;
        };
        let Some(view) = self.sessions_view_mut() else {
            return;
        };
        let target = (entry.key(), removal);
        // For a running session, report the host's refusal without arming a later removal.
        if !entry.running && view.armed.as_ref() != Some(&target) {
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

    /// Session shortcuts must enclose both the header search field and the list body.
    pub(super) fn bind_sessions_actions(body: Div, cx: &mut Context<Self>) -> Div {
        body.key_context(SESSIONS_CONTEXT)
            .on_action(cx.listener(|this, _: &RenameSelected, window, cx| {
                this.start_rename(None, window, cx)
            }))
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

    /// The search header and list body share the same matching sessions.
    pub(super) fn render_sessions_view(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let view = self.sessions_view()?;
        let muted = tokens::muted_text(cx);
        let entries = self.matching_entries(cx);
        let shown: Vec<_> = entries
            .iter()
            .filter(|entry| !is_folded(&self.toggled_groups, entry))
            .collect();
        let selected = shown
            .get(view.selected.index(&shown))
            .map(|entry| entry.key());
        let rows: Vec<_> = (0..entries.len())
            .map(|ix| {
                // Keep one child per match for scroll indexing, even if only its headers show.
                let group = v_flex().children(self.entry_headers(&entries, ix, cx));
                match is_folded(&self.toggled_groups, &entries[ix]) {
                    true => group,
                    false => group.child(self.render_entry_row(
                        view,
                        ix,
                        &entries[ix],
                        selected.as_ref(),
                        cx,
                    )),
                }
            })
            .collect();
        let keys = match view.archived {
            true => "Enter restore and open · Ctrl+H active · Esc close",
            false => {
                "Enter open · Ctrl+R rename · Ctrl+D delete · Ctrl+A archive · Ctrl+H archived · Esc close"
            }
        };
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
        let machine_folded = is_machine_folded(&self.toggled_groups, entry);
        let folded = machine_folded || is_project_folded(&self.toggled_groups, entry);
        let previous = ix.checked_sub(1).map(|ix| &entries[ix]);
        let new_machine = previous.is_none_or(|p| p.host != entry.host);
        let new_project = new_machine || previous.is_some_and(|p| p.cwd != entry.cwd);
        let machine = new_machine
            .then(|| machine_header(entry, ix == 0, machine_folded, cx).into_any_element());
        let project = (new_project && !machine_folded).then(|| {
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
        let theme = cx.theme();
        let (accent, primary, primary_hover, primary_foreground) = (
            theme.accent,
            theme.primary,
            theme.primary_hover,
            theme.primary_foreground,
        );
        let muted = tokens::muted_text(cx);
        let clicked_key = entry.key();
        let is_selected = selected == Some(&clicked_key);
        let renaming = view
            .rename
            .as_ref()
            .filter(|editor| is_selected && editor.key == clicked_key)
            .map(|editor| editor.input.clone());
        let armed = view
            .armed
            .as_ref()
            .filter(|(key, _)| is_selected && *key == clicked_key)
            .map(|(_, removal)| *removal);
        let title = match renaming {
            Some(input) => Input::new(&input).small().into_any_element(),
            None => div()
                .truncate()
                .child(entry.label.clone())
                .into_any_element(),
        };
        let note = armed.map(|removal| match removal {
            Removal::Delete => "Ctrl+D again deletes this session",
            Removal::Archive => "Ctrl+A again archives this session",
        });
        let detail_color = match (is_selected, entry.turn_busy) {
            (true, Some(false)) => primary_foreground.opacity(0.65),
            (true, _) => primary_foreground.opacity(0.8),
            (false, Some(false)) => muted.opacity(0.8),
            (false, _) => muted,
        };
        h_flex()
            .id((SharedString::from(entry.session_id.clone()), entry.host))
            .debug_selector(|| format!("session-entry-{}", entry.session_id))
            .ml(rpx(SESSION_INDENT))
            .px_3()
            .py(rpx(1.))
            .gap_2()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            // The highlight color, as the sidebar's selected row.
            .map(|el| match is_selected {
                true => el
                    .bg(primary)
                    .text_color(primary_foreground)
                    .hover(|el| el.bg(primary_hover)),
                false => el.hover(|el| el.bg(accent)),
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.click_session_entry(&clicked_key, window, cx)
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
                    .id("session-detail")
                    .flex_none()
                    .text_xs()
                    .text_color(detail_color)
                    .child(entry.detail.clone())
                    .when_some(entry.turn_busy, |el, busy| {
                        el.tooltip(move |window, cx| {
                            Tooltip::new(turn_tooltip(busy)).build(window, cx)
                        })
                    }),
            )
            .map(|el| match view.archived {
                true => el.child(self.restore_button(ix, entry, cx)),
                false => el.when(is_selected, |el| el.child(self.entry_actions(entry, cx))),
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
            .child(
                div()
                    .flex_1()
                    .key_context(FILTER_CONTEXT)
                    .child(Input::new(&view.filter).small()),
            )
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
        let button = |id: &'static str, icon, tip| {
            action_button(id, icon, tip, cx).debug_selector(|| id.to_owned())
        };
        h_flex()
            .flex_none()
            .gap_1()
            .child(
                button("entry-rename", Lucide::Pencil, "Rename (Ctrl+R)").on_click(cx.listener(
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
                    button("entry-archive", Lucide::Archive, "Archive (Ctrl+A, twice)").on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove_selected(Removal::Archive, Some(&archive), cx);
                        }),
                    ),
                )
                .child(
                    button("entry-delete", Lucide::Trash, "Delete (Ctrl+D, twice)").on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove_selected(Removal::Delete, Some(&delete), cx);
                        }),
                    ),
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

/// A row action: an icon with a tooltip.
fn action_button(
    id: impl Into<ElementId>,
    icon: Lucide,
    tip: &'static str,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (muted, secondary, foreground) =
        (tokens::muted_text(cx), theme.secondary, theme.foreground);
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
        .tooltip(|window, cx| Tooltip::new("Archived sessions (Ctrl+H)").build(window, cx))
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
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(entry.machine.clone()),
        )
        .into_any_element()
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
        .when(name != entry.cwd, |el| {
            el.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(tokens::muted_text(cx))
                    .child(entry.cwd.clone()),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests;
