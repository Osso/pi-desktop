//! Directory suggestions, listing, and path completion for the New session page.

use gpui_kit::*;

use super::{ChatView, NewSessionPage, REMOTE_LISTING_DELAY};
use crate::new_session::{
    contract_home, cwd_to_start, is_path, listing_dir, suggestions, without_trailing_slashes,
};

/// The directory being completed on machine `host` and its subdirectories'
/// names (empty until another machine answers).
pub(super) struct Listing {
    host: usize,
    dir: String,
    names: Vec<String>,
    // Dropping the listing cancels a remote request that is still waiting to be sent.
    _delay: Option<Task<()>>,
}

impl Listing {
    fn matches(&self, host: usize, dir: &str) -> bool {
        self.host == host && self.dir == dir
    }

    /// Read local names now. Wait for typing to settle before asking a remote machine.
    fn new(host: usize, dir: String, local: bool, cx: &mut Context<ChatView>) -> Self {
        let (names, delay) = if local {
            (read_subdirs(&dir), None)
        } else {
            let path = dir.clone();
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REMOTE_LISTING_DELAY).await;
                let _ = this.update(cx, |this, cx| this.request_listing(host, &path, cx));
            });
            (Vec::new(), Some(task))
        };
        Self {
            host,
            dir,
            names,
            _delay: delay,
        }
    }
}

pub(super) enum DirectoryAction {
    Tab,
    Enter,
    Create,
}

pub(super) enum DirectoryHighlight {
    First,
    Chosen { index: usize, path: String },
}

impl NewSessionPage {
    pub(super) fn highlighted_index(&self, found: &[String]) -> Option<usize> {
        let last = found.len().checked_sub(1)?;
        Some(match self.highlight.as_ref()? {
            DirectoryHighlight::First => 0,
            DirectoryHighlight::Chosen { index, path } => found
                .iter()
                .position(|p| p == path)
                .unwrap_or((*index).min(last)),
        })
    }
}

/// The names of the subdirectories of `dir` on this computer; none when it
/// cannot be read (a partly typed path).
pub(super) fn read_subdirs(dir: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            // Skip ordinary files without a path lookup. Check directories and link targets
            // by path so entries that cannot be reached are still omitted.
            let Ok(kind) = entry.file_type() else {
                return false;
            };
            (kind.is_dir() || kind.is_symlink()) && entry.path().is_dir()
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

impl ChatView {
    pub(super) fn path_changed(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.new_session_page_mut() else {
            return;
        };
        let value = page.path.read(cx).value();
        page.highlight = (!is_path(value.trim_start())).then_some(DirectoryHighlight::First);
        page.error = None;
        self.sync_directory_listing(cx);
        cx.notify();
    }

    /// Keep local listings available offline; remote listings require an online machine.
    pub(in crate::app) fn sync_directory_listing(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.new_session_page() else {
            return;
        };
        let value = page.path.read(cx).value();
        let typed = value.trim_start();
        let wanted = page.host.and_then(|ix| {
            let host = &self.hosts.list[ix];
            if !host.local && !host.is_online() {
                return None;
            }
            let home = self.machine_home(ix);
            listing_dir(typed, home.as_deref()).map(|dir| (ix, dir))
        });
        let current = page.listing.as_ref().map(|l| (l.host, &l.dir));
        if current == wanted.as_ref().map(|(ix, dir)| (*ix, dir)) {
            return;
        }
        let listing = wanted.map(|(ix, dir)| Listing::new(ix, dir, self.hosts.list[ix].local, cx));
        if let Some(page) = self.new_session_page_mut() {
            page.listing = listing;
        }
    }

    fn request_listing(&mut self, ix: usize, dir: &str, cx: &mut Context<Self>) {
        let listing = self
            .new_session_page()
            .and_then(|page| page.listing.as_ref());
        if !listing.is_some_and(|listing| listing.matches(ix, dir)) {
            return;
        }
        match self.hosts.list_directory(ix, dir) {
            Ok(()) => self.flush(cx),
            Err(error) => log::warn!("list_directory {dir}: {error}"),
        }
    }

    /// The subdirectories of `dir` on machine `ix`; a reply for a directory
    /// or machine the page no longer completes is stale and dropped.
    pub(in crate::app) fn directory_listed(
        &mut self,
        ix: usize,
        dir: &str,
        names: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(listing) = self
            .new_session_page_mut()
            .and_then(|page| page.listing.as_mut())
            .filter(|listing| listing.matches(ix, dir))
        {
            listing.names = names;
            cx.notify();
        }
    }

    /// The suggested directories (full paths) and the chosen machine's home.
    pub(super) fn new_session_suggestions(&self, cx: &App) -> (Vec<String>, Option<String>) {
        let Some(page) = self.new_session_page() else {
            return (Vec::new(), None);
        };
        let Some(ix) = page.host else {
            return (Vec::new(), None);
        };
        let typed = page.path.read(cx).value();
        let home = self.machine_home(ix);
        let listed = |dir: &str| {
            page.listing
                .as_ref()
                .filter(|listing| listing.matches(ix, dir))
                .map(|listing| listing.names.as_slice())
        };
        let projects = self.machine_projects(ix, home.as_deref());
        let found = suggestions(&typed, home.as_deref(), &projects, listed);
        (found, home)
    }

    /// ↑/↓ move the highlight over the suggestions. True when handled.
    pub(super) fn on_new_session_key(
        &mut self,
        keystroke: &Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        let down = match keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            _ => return false,
        };
        let m = &keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift || self.new_session_starting() {
            return false;
        }
        let found = self.new_session_suggestions(cx).0;
        let Some(page) = self.new_session_page_mut() else {
            return false;
        };
        let current = page.highlighted_index(&found);
        let next = if down {
            found
                .len()
                .checked_sub(1)
                .map(|last| current.map_or(0, |ix| (ix + 1).min(last)))
        } else {
            current.map(|ix| ix.saturating_sub(1))
        };
        page.highlight = next.map(|index| DirectoryHighlight::Chosen {
            index,
            path: found[index].clone(),
        });
        if let Some(ix) = next {
            page.scroll.scroll_to_item(ix);
        }
        cx.notify();
        true
    }

    pub(super) fn pick_directory(
        &mut self,
        host: Option<usize>,
        mut shown: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self
            .new_session_page()
            .filter(|p| p.host == host && !p.start.is_waiting())
        else {
            return;
        };
        // A final slash keeps a directory's own whitespace distinct from input padding.
        if shown.ends_with(char::is_whitespace) {
            shown.push('/');
        }
        // A click on a suggestion takes the focus: give it back, so Enter creates.
        page.path.update(cx, |input, cx| {
            input.set_value(shown, window, cx);
            input.focus(window, cx);
        });
        self.path_changed(cx);
    }

    /// Tab completes. Enter completes a highlighted path, otherwise it starts a session.
    /// The Create button always starts a session.
    pub(super) fn submit_directory(
        &mut self,
        action: DirectoryAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = self.new_session_page().filter(|p| !p.start.is_waiting()) else {
            return;
        };
        let (found, home) = self.new_session_suggestions(cx);
        let selected = page.highlighted_index(&found).map(|ix| &found[ix]);
        let typed = page.path.read(cx).value();
        let completion = match action {
            DirectoryAction::Tab if found.is_empty() => return,
            DirectoryAction::Tab => selected.or(found.first()),
            DirectoryAction::Enter if is_path(typed.trim_start()) => selected,
            _ => None,
        };
        if let Some(path) = completion {
            let mut shown = contract_home(path, home.as_deref());
            if !shown.ends_with('/') {
                shown.push('/');
            }
            self.pick_directory(page.host, shown, window, cx);
            return;
        }
        let Some(ix) = page.host else {
            let error = "No machine is online to start the session on.".to_owned();
            self.set_new_session_error(error, cx);
            return;
        };
        let directory = match selected {
            Some(path) => Ok(without_trailing_slashes(path.clone())),
            None => cwd_to_start(&typed, home.as_deref()),
        };
        self.start_in_directory(ix, directory, cx);
    }
}
