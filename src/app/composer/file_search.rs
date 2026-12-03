//! `@file` completion: a gitignore-aware search of the open session's
//! directory, off the UI thread, once per (cwd, query). Enter or Tab pressed
//! before it ends completes when it does.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;

use super::super::ChatView;
use super::super::hosts::Selected;
use super::file_query;

/// `@file` matches shown above the composer; Enter and Tab take the first.
const FILE_SUGGESTIONS: usize = 6;

/// The `@file` search for the composer's (cwd, query).
pub(in crate::app) struct FileSearch {
    key: (PathBuf, String),
    /// None while the directory walk runs.
    matches: Option<Vec<String>>,
    /// Enter or Tab pressed before the walk ended.
    waiting: Option<WaitingCompletion>,
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for FileSearch {
    /// A replaced search stops its walk.
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

struct WaitingCompletion {
    owner: Option<Selected>,
    text: String,
    submit: bool,
}

impl ChatView {
    /// The matches shown above the composer; empty while the search runs.
    pub(in crate::app) fn file_suggestions(&self) -> &[String] {
        self.file_search
            .as_ref()
            .and_then(|search| search.matches.as_deref())
            .unwrap_or_default()
    }

    /// Complete the composer's final `@file` token with the best match. While
    /// the search runs, wait for it: Enter (`submit`) then sends the text if
    /// nothing matched. False when there is no token to complete.
    pub(super) fn complete_file_token(
        &mut self,
        text: &str,
        submit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((start, _)) = file_query(text) else {
            return false;
        };
        self.refresh_file_search(window, cx);
        let Some(search) = self.file_search.as_mut() else {
            return false;
        };
        let Some(matches) = &search.matches else {
            search.waiting = Some(WaitingCompletion {
                owner: self.draft_owner.clone(),
                text: text.to_owned(),
                submit,
            });
            return true;
        };
        let Some(path) = matches.first() else {
            return false;
        };
        let completed = format!("{}@{} ", &text[..start], path);
        self.insert_completion(completed, window, cx);
        true
    }

    /// The (cwd, query) the composer text searches now; None without an
    /// `@file` token or a local working directory.
    fn file_search_key(&self, cx: &App) -> Option<(PathBuf, String)> {
        let text = self.input.read(cx).value();
        let (_, query) = file_query(&text)?;
        Some((self.local_cwd()?, query.to_owned()))
    }

    /// Start the `@file` search for the composer text when its query or
    /// working directory changed. It walks the directory off the UI thread;
    /// a newer query cancels it.
    pub(in crate::app) fn refresh_file_search(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(key) = self.file_search_key(cx) else {
            self.file_search = None;
            return;
        };
        if self
            .file_search
            .as_ref()
            .is_some_and(|search| search.key == key)
        {
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let walk = {
            let (cwd, query) = key.clone();
            let cancelled = cancelled.clone();
            cx.background_executor().spawn(async move {
                crate::files::search(&cwd, &query, FILE_SUGGESTIONS, &cancelled)
            })
        };
        let searched = key.clone();
        let task = cx.spawn_in(window, async move |view, cx| {
            let found = walk.await;
            let _ = view.update_in(cx, |chat, window, cx| {
                chat.finish_file_search(&searched, found, window, cx)
            });
        });
        self.file_search = Some(FileSearch {
            key,
            matches: None,
            waiting: None,
            cancelled,
            _task: task,
        });
    }

    /// Show the matches; a completion waiting for them applies only to the
    /// same session and unchanged composer text.
    fn finish_file_search(
        &mut self,
        key: &(PathBuf, String),
        found: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The composer or the directory may have changed since the last repaint.
        if self.file_search_key(cx).as_ref() != Some(key) {
            return;
        }
        let Some(search) = self
            .file_search
            .as_mut()
            .filter(|search| search.key == *key)
        else {
            return;
        };
        search.matches = Some(found);
        let waiting = search.waiting.take();
        cx.notify();
        let Some(waiting) = waiting else {
            return;
        };
        if waiting.owner != self.draft_owner || self.input.read(cx).value() != waiting.text.as_str()
        {
            return;
        }
        if waiting.submit {
            self.submit(window, cx);
        } else {
            self.complete_command(false, window, cx);
        }
    }
}
