//! Files attached with the composer's paperclip (a file picker), dropped on
//! the window, or pasted (see [`super::paste`]). A session on this computer
//! reads them at their paths. Another machine cannot: images travel in the
//! prompt as `ImageContent`, and its pi server stores a copy of every attached
//! file for the session as soon as it is attached (`write_session_file`), so
//! the message names the copy. The copy stays until the session is deleted.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use gpui_kit::*;

use super::ChatView;
use super::hosts::Selected;
use crate::server::FileReply;

/// The largest file the pi server stores for a session.
const COPY_LIMIT: u64 = 40 * 1024 * 1024;

/// The copy of an attached file on the machine it was attached for.
pub(super) struct Upload {
    pub host: String,
    pub state: UploadState,
    /// The local file's change time when the copy started.
    pub modified: Option<SystemTime>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

pub(super) enum UploadState {
    /// The number of the copy: a later copy of the same file replaces it.
    Copying(u64),
    Copied(String),
    Failed(String),
}

/// Copies by local path.
pub(super) type Uploads = HashMap<PathBuf, Upload>;

pub(super) fn image_mime_type(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

/// The file's content in base64 (blocking).
fn encode_file(path: &Path) -> Result<String> {
    let size = std::fs::metadata(path)?.len();
    if size > COPY_LIMIT {
        bail!("the file is larger than 40 MiB, the limit for a session on another machine");
    }
    Ok(base64::engine::general_purpose::STANDARD.encode(std::fs::read(path)?))
}

/// A message sent while its attachments still copied to the session's
/// machine: it waits, shown as sending, and goes once they all have.
pub(super) struct WaitingSend {
    /// Recipient when submitted, independent of the transcript shown after a copy.
    pub agent: Option<String>,
    pub typed: String,
    pub files: Vec<PathBuf>,
    /// A follow-up (Alt+Enter, or Enter queuing during a turn), else a prompt or steer.
    pub follow_up: bool,
}

/// Whether `path` is still copying to `host`.
pub(super) fn is_copying(path: &Path, host: Option<&str>, uploads: &Uploads) -> bool {
    host.zip(uploads.get(path))
        .is_some_and(|(host, u)| u.host == host && matches!(u.state, UploadState::Copying(_)))
}

/// The oldest waiting messages whose copies have all ended (copied or
/// failed), in the order they were sent: a message waits behind an earlier one.
pub(super) fn take_copied(
    waiting: &mut VecDeque<WaitingSend>,
    host: Option<&str>,
    uploads: &Uploads,
) -> Vec<WaitingSend> {
    let ready = waiting
        .iter()
        .take_while(|w| !w.files.iter().any(|p| is_copying(p, host, uploads)))
        .count();
    waiting.drain(..ready).collect()
}

/// The paths a message names for `files`: the local paths for this computer
/// (`host` None), else the copies on `host`. Err when a copy failed, went to
/// another machine or is still running (a message waits for its copies, see
/// [`take_copied`]).
pub(super) fn message_paths(
    files: &[PathBuf],
    host: Option<&str>,
    uploads: &Uploads,
) -> Result<Vec<String>, String> {
    files
        .iter()
        .map(|path| match host {
            Some(host) => uploaded_message_path(path, host, uploads),
            None => local_message_path(path),
        })
        .collect()
}

fn local_message_path(path: &Path) -> Result<String, String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        format!("Cannot send the local attachment {path:?}: the path is not valid UTF-8. Rename the file and attach it again.")
    })
}

fn uploaded_message_path(path: &Path, host: &str, uploads: &Uploads) -> Result<String, String> {
    let name = path.display();
    let Some(upload) = uploads.get(path) else {
        return Err(format!("{name} is not on {host}"));
    };
    if upload.host != host {
        let to = &upload.host;
        return Err(format!(
            "{name} was copied to {to}; attach it again for this session on {host}"
        ));
    }
    match &upload.state {
        UploadState::Copied(remote) => Ok(remote.clone()),
        UploadState::Copying(_) => Err(format!("{name} is still copying to {host}")),
        UploadState::Failed(error) => Err(format!("Could not copy {name}: {error}")),
    }
}

impl ChatView {
    /// The paperclip: pick files to attach.
    pub(super) fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.session.selected.clone() else {
            return;
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match picked.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.notice(
                            format!("Could not open the file picker: {error:#}"),
                            true,
                            cx,
                        )
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.attach_files_for(Some(&owner), &paths, cx)
            });
        })
        .detach();
    }

    /// Attach `paths` (dropped or picked); folders are refused.
    pub(super) fn attach_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        self.attach_files_for(self.session.selected.clone().as_ref(), paths, cx);
    }

    fn attach_files_for(
        &mut self,
        owner: Option<&Selected>,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        if owner == self.session.selected.as_ref() && self.composer_pending() {
            return;
        }
        let mut seen: std::collections::HashSet<_> =
            self.attachment_paths_for(owner).iter().cloned().collect();
        for path in paths {
            if path.is_dir() {
                self.notice(
                    format!("{} is a folder: attach files", path.display()),
                    true,
                    cx,
                );
            } else if seen.insert(path.clone()) {
                self.append_attachment_for(owner, path.clone(), cx);
            }
        }
    }

    fn attachment_paths_for(&self, owner: Option<&Selected>) -> &[PathBuf] {
        match owner {
            Some(owner) if Some(owner) != self.composer.draft_owner.as_ref() => self
                .composer
                .drafts
                .get(owner)
                .map_or(&[], |draft| draft.files.as_slice()),
            _ => &self.composer.files,
        }
    }

    /// Add one attachment; for a session on another machine, start its copy.
    pub(super) fn attach_file_for(
        &mut self,
        owner: Option<&Selected>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !self.attachment_paths_for(owner).contains(&path) {
            self.append_attachment_for(owner, path, cx);
        }
    }

    fn append_attachment_for(
        &mut self,
        owner: Option<&Selected>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let (files, _) = self.attachment_draft_for(owner);
        files.push(path.clone());
        if let Some(owner) = owner {
            self.queue_attachment_upload(owner, path, cx);
        }
        cx.notify();
    }

    fn attachment_draft_for(
        &mut self,
        owner: Option<&Selected>,
    ) -> (&mut Vec<PathBuf>, &mut Uploads) {
        match owner {
            Some(owner) if Some(owner) != self.composer.draft_owner.as_ref() => {
                let draft = self.composer.drafts.entry(owner.clone()).or_default();
                (&mut draft.files, &mut draft.uploads)
            }
            _ => (&mut self.composer.files, &mut self.composer.uploads),
        }
    }

    /// Start copies for files carried in from a snapshot or the unowned editor.
    pub(super) fn upload_carried_files(&mut self, cx: &mut Context<Self>) {
        if self.composer.files.is_empty() {
            return;
        }
        let Some(owner) = self.composer.draft_owner.clone() else {
            return;
        };
        if self.hosts.list[owner.host].local {
            return;
        }
        let files: Vec<_> = self
            .composer
            .files
            .iter()
            .filter(|file| !self.composer.uploads.contains_key(*file))
            .cloned()
            .collect();
        for file in files {
            self.queue_attachment_upload(&owner, file, cx);
        }
    }

    /// A file saved again since its copy, or whose copy failed, is copied again,
    /// so that the message names what the file now holds. A deleted file keeps its copy.
    pub(super) fn copy_changed_files_again(&mut self, files: &[PathBuf], cx: &mut Context<Self>) {
        let Some(owner) = self.composer.draft_owner.clone() else {
            return;
        };
        for file in files {
            let Some(upload) = self.composer.uploads.get(file) else {
                continue;
            };
            let failed = matches!(upload.state, UploadState::Failed(_));
            let changed = |now| failed || upload.modified.is_some_and(|copied| copied != now);
            if modified(file).is_some_and(changed) {
                self.queue_attachment_upload(&owner, file.clone(), cx);
            }
        }
    }

    fn queue_attachment_upload(&mut self, owner: &Selected, path: PathBuf, cx: &mut Context<Self>) {
        let host = &self.hosts.list[owner.host];
        if host.local {
            return;
        }
        let host = host.host_id.clone();
        self.composer.next_upload += 1;
        let copy = self.composer.next_upload;
        let (_, uploads) = self.attachment_draft_for(Some(owner));
        uploads.insert(
            path.clone(),
            Upload {
                host,
                state: UploadState::Copying(copy),
                modified: modified(&path),
            },
        );
        self.start_upload(owner.clone(), path, copy, cx);
    }

    fn start_upload(&self, owner: Selected, path: PathBuf, copy: u64, cx: &mut Context<Self>) {
        let turn = self.composer.upload_turn.clone();
        let encoding = {
            let path = path.clone();
            cx.background_executor()
                .spawn(async move { encode_file(&path) })
        };
        cx.spawn(async move |this, cx| {
            let result = async {
                // The server closes a link with more than 64 MiB queued: one file at a time.
                let _turn = turn.lock().await;
                let data = encoding.await?;
                let reply = this
                    .update(cx, |this, cx| this.store_copy(&owner, &path, &data, cx))?
                    .map_err(anyhow::Error::msg)?;
                let reply = reply
                    .await
                    .context("the connection to the pi server ended")?;
                let stored = reply.map_err(anyhow::Error::msg)?;
                let remote = stored["path"].as_str().context("the reply has no path")?;
                Ok(remote.to_owned())
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_upload(&owner, &path, copy, result, cx)
            });
        })
        .detach();
    }

    fn store_copy(
        &mut self,
        owner: &Selected,
        path: &Path,
        data: &str,
        cx: &mut Context<Self>,
    ) -> Result<FileReply, String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let reply = self
            .hosts
            .write_session_file(owner.host, &owner.session_id, &name, data)?;
        self.flush(cx);
        Ok(reply)
    }

    /// Selection can change before the next render moves the old draft out
    /// of the composer. Route the copy to the draft that owns the file.
    pub(super) fn finish_upload(
        &mut self,
        owner: &Selected,
        path: &Path,
        copy: u64,
        result: Result<String>,
        cx: &mut Context<Self>,
    ) {
        let upload = if self.composer.draft_owner.as_ref() == Some(owner) {
            self.composer.uploads.get_mut(path)
        } else {
            self.composer
                .drafts
                .get_mut(owner)
                .and_then(|draft| draft.uploads.get_mut(path))
        };
        let Some(upload) = upload else {
            return;
        };
        if !matches!(&upload.state, UploadState::Copying(running) if *running == copy) {
            return;
        }
        upload.state = match result {
            Ok(remote) => UploadState::Copied(remote),
            Err(error) => UploadState::Failed(format!("{error:#}")),
        };
        if self.session.selected.as_ref() == Some(owner) {
            if let UploadState::Failed(error) = &upload.state {
                let notice = format!("Could not copy {}: {error}", path.display());
                self.notice(notice, true, cx);
            }
            self.send_copied(cx);
        }
        cx.notify();
    }

    /// Remove the selected file and its copy state, even if its chip moved.
    pub(super) fn remove_attachment(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(ix) = self.composer.files.iter().position(|file| file == path) {
            self.composer.files.remove(ix);
            self.composer.uploads.remove(path);
            cx.notify();
        }
    }

    /// Send the waiting messages whose copies have ended.
    pub(super) fn send_copied(&mut self, cx: &mut Context<Self>) {
        // Another session opened since: the next render returns the waiting
        // messages to the draft of the session they were for (`swap_draft`).
        if self.session.selected != self.composer.draft_owner {
            return;
        }
        let host = self.other_machine();
        for message in take_copied(
            &mut self.composer.waiting,
            host.as_deref(),
            &self.composer.uploads,
        ) {
            self.send_message(message, cx);
        }
        cx.notify();
    }

    /// The copy state of an attachment, for its chip.
    pub(super) fn upload_state(&self, path: &Path) -> Option<&UploadState> {
        self.composer.uploads.get(path).map(|u| &u.state)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Upload, UploadState, Uploads, WaitingSend, image_mime_type, message_paths, take_copied,
    };
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};

    fn message(typed: &str, files: &[&str]) -> WaitingSend {
        WaitingSend {
            agent: None,
            typed: typed.into(),
            files: files.iter().map(PathBuf::from).collect(),
            follow_up: false,
        }
    }

    fn typed(sent: &[WaitingSend]) -> Vec<&str> {
        sent.iter().map(|m| m.typed.as_str()).collect()
    }

    /// The report: Enter right after pasting a screenshot for a session on
    /// aso refused the message with "... is still copying to aso". It now
    /// waits for the copy and goes with the copy's path, and a later message
    /// waits behind it.
    #[test]
    fn a_message_sent_while_its_screenshot_copies_waits_then_goes_with_the_copy() {
        let shot = "/tmp/pi-clipboard-1-2.png";
        let mut uploads = Uploads::new();
        let copying_to = |host: &str| Upload {
            host: host.into(),
            modified: None,
            state: UploadState::Copying(9),
        };
        uploads.insert(shot.into(), copying_to("aso"));
        let mut waiting = VecDeque::from([
            message("did the screenshot copy?", &[shot]),
            message("and now?", &[]),
        ]);

        assert!(take_copied(&mut waiting, Some("aso"), &uploads).is_empty());
        assert_eq!(waiting.len(), 2);

        uploads.insert(
            shot.into(),
            Upload {
                host: "aso".into(),
                modified: None,
                state: UploadState::Copied("/sessions/s1-files/9-shot.png".into()),
            },
        );
        let sent = take_copied(&mut waiting, Some("aso"), &uploads);
        assert_eq!(typed(&sent), ["did the screenshot copy?", "and now?"]);
        assert!(waiting.is_empty());
        assert_eq!(
            message_paths(&sent[0].files, Some("aso"), &uploads).unwrap(),
            ["/sessions/s1-files/9-shot.png"]
        );

        // A failed copy ends the wait too; sending it then reports the failure.
        uploads.insert(
            shot.into(),
            Upload {
                host: "aso".into(),
                modified: None,
                state: UploadState::Failed("the disk is full".into()),
            },
        );
        waiting.push_back(message("retry", &[shot]));
        let sent = take_copied(&mut waiting, Some("aso"), &uploads);
        assert_eq!(typed(&sent), ["retry"]);
        assert_eq!(
            message_paths(&sent[0].files, Some("aso"), &uploads).unwrap_err(),
            "Could not copy /tmp/pi-clipboard-1-2.png: the disk is full"
        );

        // A session on this computer reads the file itself: nothing waits.
        uploads.insert(shot.into(), copying_to("aso"));
        waiting.push_back(message("local", &[shot]));
        assert_eq!(typed(&take_copied(&mut waiting, None, &uploads)), ["local"]);
    }

    #[test]
    fn image_types_follow_the_extension() {
        assert!(
            image_mime_type(Path::new("/a/B.PNG")) == Some("image/png")
                && image_mime_type(Path::new("/a/b.mp4")).is_none()
        );
    }

    #[test]
    fn a_message_names_the_local_files_or_their_copies_on_the_session_machine() {
        let clip = PathBuf::from("/home/me/clip.mp4");
        let shot = PathBuf::from("/tmp/shot.png");
        let files = [clip.clone(), shot.clone()];
        let mut uploads = Uploads::new();
        assert_eq!(
            message_paths(&files, None, &uploads).unwrap(),
            ["/home/me/clip.mp4", "/tmp/shot.png"]
        );

        let upload = |state| Upload {
            host: "aso".into(),
            modified: None,
            state,
        };
        uploads.insert(
            clip.clone(),
            upload(UploadState::Copied("/sessions/s1-files/1-clip.mp4".into())),
        );
        assert_eq!(
            message_paths(&files, Some("aso"), &uploads).unwrap_err(),
            "/tmp/shot.png is not on aso"
        );
        uploads.insert(shot.clone(), upload(UploadState::Copying(1)));
        assert_eq!(
            message_paths(&files, Some("aso"), &uploads).unwrap_err(),
            "/tmp/shot.png is still copying to aso"
        );
        uploads.insert(
            shot.clone(),
            upload(UploadState::Copied("/sessions/s1-files/2-shot.png".into())),
        );
        assert_eq!(
            message_paths(&files, Some("aso"), &uploads).unwrap(),
            [
                "/sessions/s1-files/1-clip.mp4",
                "/sessions/s1-files/2-shot.png"
            ]
        );
        assert_eq!(
            message_paths(&files[..1], Some("agent-server"), &uploads).unwrap_err(),
            "/home/me/clip.mp4 was copied to aso; attach it again for this session on agent-server"
        );
        uploads.insert(
            clip.clone(),
            upload(UploadState::Failed("the disk is full".into())),
        );
        assert_eq!(
            message_paths(&files[..1], Some("aso"), &uploads).unwrap_err(),
            "Could not copy /home/me/clip.mp4: the disk is full"
        );
    }
}
