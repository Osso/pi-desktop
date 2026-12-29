//! Each process can own several windows. Publish each window's files together,
//! and keep its snapshot locked until the restored session has attached.
use std::fs::{self, File};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::{App, Context, Window};
use serde::{Deserialize, Serialize};

use super::composer::Steered;
use super::{ChatView, composer::restart::RestartDraft, hosts::Selected};
use crate::server::Hosts;

pub(super) mod questions;
use questions::QuestionDraft;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct SessionKey {
    hub: String,
    host: String,
    session_id: String,
}

impl SessionKey {
    fn capture(hosts: &Hosts, selection: &Selected) -> Self {
        let machine = &hosts.list[selection.host];
        Self {
            hub: hosts.accounts[machine.user()].hub.clone(),
            host: machine.host_id.clone(),
            session_id: selection.session_id.clone(),
        }
    }

    fn resolve(self, hosts: &mut Hosts) -> Result<Selected> {
        let account = hosts
            .accounts
            .iter()
            .position(|a| a.hub == self.hub)
            .with_context(|| format!("saved account {} is not configured", self.hub))?;
        Ok(Selected {
            host: hosts.host_index(account, &self.host),
            session_id: self.session_id,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct SavedDraft {
    owner: Option<SessionKey>,
    draft: RestartDraft,
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    selected: Option<SessionKey>,
    agent: Option<String>,
    drafts: Vec<SavedDraft>,
    #[serde(default)]
    questions: Vec<QuestionDraft>,
    #[serde(default)]
    task_edits: super::tasks::Drafts,
    #[serde(default)]
    task_additions: super::tasks::AdditionDrafts,
    #[serde(default)]
    task_notes: super::tasks::Notes,
    #[serde(default)]
    task_deliveries: Vec<(SessionKey, super::tasks::delivery::SavedDelivery)>,
    /// Messages a child agent accepted and has not read yet.
    #[serde(default)]
    steers: Vec<(SessionKey, Steered)>,
}

pub(crate) struct SavedWindow {
    dir: PathBuf,
    file: File,
}

fn state_dir() -> Result<PathBuf> {
    crate::hub::state_dir().context("HOME is not set")
}

pub(crate) fn saved_windows() -> Result<Vec<SavedWindow>> {
    read_windows(&state_dir()?)
}

fn read_windows(root: &Path) -> Result<Vec<SavedWindow>> {
    if !root.try_exists()? {
        return Ok(Vec::new());
    }
    let mut windows = Vec::new();
    for item in fs::read_dir(root)? {
        let entry = item?;
        if !entry.file_name().as_encoded_bytes().starts_with(b"window-")
            || !entry.file_type()?.is_dir()
        {
            continue;
        }
        let dir = entry.path();
        let file = File::open(dir.join("snapshot.json"))?;
        match file.try_lock() {
            Ok(()) => windows.push(SavedWindow { dir, file }),
            Err(std::fs::TryLockError::WouldBlock) => continue,
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    Ok(windows)
}

#[derive(Default)]
pub(super) struct WindowState {
    source: Option<SavedWindow>,
    target: Option<Selected>,
    agent: Option<String>,
    saved: bool,
    /// Unsent answers whose form is not shown, each for one question.
    questions: Vec<QuestionDraft>,
}

impl ChatView {
    pub(crate) fn enable_restart(
        &mut self,
        saved: Option<SavedWindow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(saved) = saved {
            self.restore_or_set_aside(saved, window, cx);
        }
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let result = view.update(cx, |chat, cx| chat.save_before_close(cx));
            if let Err(error) = result.and_then(|saved| saved) {
                let message = format!("Could not save Pi Desktop: {error:#}");
                log::error!("{message}");
                window.push_notification(Notification::error(message), cx);
                return false;
            }
            true
        });
        cx.on_app_quit(|chat, cx| {
            if let Err(error) = chat.save_before_close(cx) {
                crate::exit_with(error.context("save Pi Desktop on shutdown"), 1);
            }
            chat.composer.pasted_images.remove_all();
            async {}
        })
        .detach();
    }

    /// A window that cannot be restored opens empty. Its saved state stays on
    /// disk under a name that later starts do not read.
    fn restore_or_set_aside(
        &mut self,
        saved: SavedWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = saved.dir.clone();
        let Err(error) = self.restore_window(saved, window, cx) else {
            return;
        };
        let kept = dir.with_file_name(
            (dir.file_name().unwrap_or_default().to_string_lossy()).replacen(
                "window-",
                "unrestored-",
                1,
            ),
        );
        let place = match fs::rename(&dir, &kept) {
            Ok(()) => kept,
            Err(error) => {
                log::error!("set aside {}: {error}", dir.display());
                dir
            }
        };
        let message = format!(
            "Could not restore a window: {error:#}. Its saved state is in {}",
            place.display()
        );
        log::error!("{message}");
        window.push_notification(Notification::error(message), cx);
    }

    fn save_before_close(&mut self, cx: &App) -> Result<()> {
        if !self.restart.saved {
            self.save_window(&state_dir()?, cx)?;
            self.restart.saved = true;
        }
        Ok(())
    }

    fn save_window(&mut self, root: &Path, cx: &App) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)?;
        let staging = tempfile::Builder::new()
            .prefix(".saving-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        let snapshot = self.capture_window(staging.path(), cx)?;
        let mut file = File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(staging.path().join("snapshot.json"))?;
        serde_json::to_writer(&mut file, &snapshot)?;
        file.sync_all()?;
        let suffix = staging
            .path()
            .file_name()
            .context("missing staging directory name")?
            .to_string_lossy();
        let destination = root.join(format!("window-{}", suffix.trim_start_matches(".saving-")));
        fs::rename(staging.path(), destination)?;
        File::open(root)?.sync_all()?;
        // A second shutdown may occur before the hub answered the first restore.
        self.remove_restored_snapshot();
        Ok(())
    }

    fn capture_window(&self, dir: &Path, cx: &App) -> Result<Snapshot> {
        let key = |owner: &Selected| SessionKey::capture(&self.hosts, owner);
        let drafts = self
            .capture_restart_drafts(dir, cx)?
            .into_iter()
            .map(|(owner, draft)| SavedDraft {
                owner: owner.as_ref().map(key),
                draft,
            })
            .collect();
        let selected = self
            .session
            .selected
            .as_ref()
            .or(self.restart.target.as_ref())
            .map(key);
        Ok(Snapshot {
            selected,
            agent: self.restart_agent(),
            drafts,
            questions: self.unsent_question_drafts(cx),
            task_edits: self.tasks.drafts(cx),
            task_additions: self.tasks.addition_drafts(cx),
            task_notes: self.tasks.notes(cx),
            task_deliveries: self
                .tasks
                .deliveries
                .snapshot()
                .map(|(owner, message)| (key(owner), message))
                .collect(),
            steers: (self.composer.steered.iter())
                .filter_map(|steer| Some((key(steer.owner.as_ref()?), steer.clone())))
                .collect(),
        })
    }

    fn restart_agent(&self) -> Option<String> {
        if self.session.selected.is_none() {
            return self.restart.agent.clone();
        }
        self.session
            .child
            .as_ref()
            .map(|child| child.id.clone())
            .or_else(|| self.session.pending_agent.clone())
    }

    fn restore_window(
        &mut self,
        saved: SavedWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let snapshot: Snapshot = serde_json::from_reader(&saved.file)
            .with_context(|| format!("read {}", saved.dir.display()))?;
        let deliveries = snapshot
            .task_deliveries
            .into_iter()
            .map(|(key, message)| Ok((key.resolve(&mut self.hosts)?, message)))
            .collect::<Result<Vec<_>>>()?;
        for (owner, message) in deliveries {
            self.tasks.deliveries.restore(owner, message);
        }
        let target = snapshot
            .selected
            .map(|key| key.resolve(&mut self.hosts))
            .transpose()?;
        let mut drafts = Vec::new();
        for entry in snapshot.drafts {
            let owner = entry
                .owner
                .map(|key| key.resolve(&mut self.hosts))
                .transpose()?;
            drafts.push((owner, entry.draft));
        }
        let mut steers = Vec::new();
        for (key, mut steer) in snapshot.steers {
            steer.owner = Some(key.resolve(&mut self.hosts)?);
            steers.push(steer);
        }
        self.restore_restart_drafts(&drafts, &saved.dir, window, cx)?;
        self.composer.steered = steers;
        for question in &snapshot.questions {
            question.validate()?;
        }
        self.restore_task_drafts(snapshot.task_edits, window, cx);
        self.restore_task_additions(snapshot.task_additions, window, cx);
        self.restore_task_notes(snapshot.task_notes, window, cx);
        self.restart.questions = snapshot.questions;
        self.restart.source = Some(saved);
        self.restart.target = target;
        self.restart.agent = snapshot.agent;
        self.open_restored_session(cx);
        cx.notify();
        Ok(())
    }

    pub(super) fn open_restored_session(&mut self, cx: &mut Context<Self>) {
        let Some(target) = &self.restart.target else {
            return;
        };
        // Another page may hold typed text: the session opens once it closes.
        if self.session.selected.is_some() || self.session.loading || self.body_view() {
            return;
        }
        let host = &self.hosts.list[target.host];
        let Some(row) = host.session(&target.session_id) else {
            return;
        };
        if !host.is_online() || row.loading || row.in_terminal() {
            return;
        }
        let target = target.clone();
        if !row.is_live() {
            self.session.selected = Some(target);
            self.session.worker_stopped = true;
            return;
        }
        self.open_session(target.host, &target.session_id, cx);
        self.session.pending_agent = self.restart.agent.clone();
    }

    pub(super) fn finish_window_restore(&mut self) {
        if self.restart.source.is_none()
            || self.session.loading
            || self.session.pending_agent.is_some()
        {
            return;
        }
        if let Some(target) = &self.restart.target {
            let attached = self.hosts.list[target.host].attachment().is_some();
            if self.session.selected.as_ref() != Some(target)
                || !(attached || self.session.worker_stopped)
            {
                return;
            }
        }
        self.remove_restored_snapshot();
    }

    fn remove_restored_snapshot(&mut self) {
        if let Some(saved) = self.restart.source.take()
            && let Err(error) = fs::remove_dir_all(&saved.dir)
        {
            log::error!("remove restored window {}: {error}", saved.dir.display());
        }
        self.restart.target = None;
        self.restart.agent = None;
    }
}

#[cfg(test)]
mod tests;
