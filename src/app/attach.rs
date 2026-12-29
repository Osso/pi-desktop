//! Files attached with the composer's paperclip (a file picker), dropped on
//! the window, or pasted (see [`super::paste`]). A session on this computer
//! reads them at their paths. Another machine cannot: images travel in the
//! prompt as `ImageContent`, and every attached file is also copied there with
//! `scp` as soon as it is attached (a video can take a while), so the message
//! names the copy. The machine's host id is its ssh name, as for the hub.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use gpui_kit::*;

use super::ChatView;
use super::hosts::Selected;

/// The directory the copies go to on the other machine.
const UPLOAD_DIR: &str = "/tmp/pi-desktop-uploads";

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
    Copying(String),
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

/// The path of the copy of `local` on the other machine: a unique prefix and
/// the file name with only safe characters.
fn remote_path(local: &Path, nanos: u128) -> String {
    let name: String = local
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into())
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '_',
        })
        .collect();
    format!("{UPLOAD_DIR}/{nanos}-{name}")
}

/// Copy `local` to `host:remote` (blocking).
fn copy_to_host(host: &str, local: &Path, remote: &str) -> Result<()> {
    let mkdir = Command::new("ssh")
        .args(crate::hub::SSH_OPTIONS)
        .args([host, "mkdir", "-p", UPLOAD_DIR])
        .output()
        .context("start ssh")?;
    if !mkdir.status.success() {
        bail!(
            "ssh {host}: {}",
            String::from_utf8_lossy(&mkdir.stderr).trim()
        );
    }
    let copy = Command::new("scp")
        .arg("-q")
        .args(crate::hub::SSH_OPTIONS)
        .arg(local)
        .arg(format!("{host}:{remote}"))
        .output()
        .context("start scp")?;
    if !copy.status.success() {
        bail!(
            "scp to {host}: {}",
            String::from_utf8_lossy(&copy.stderr).trim()
        );
    }
    Ok(())
}

/// Successful transfers outlive their attachment chips and drafts. Keep the
/// registry shared with the copy workers and the application's quit callback.
#[derive(Clone, Default)]
pub(super) struct RemoteCopies(Arc<Mutex<BTreeMap<String, Vec<String>>>>);

impl RemoteCopies {
    pub(super) fn copy_with(
        &self,
        host: &str,
        remote: &str,
        copy: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        copy()?;
        self.0
            .lock()
            .expect("remote copies")
            .entry(host.to_owned())
            .or_default()
            .push(remote.to_owned());
        Ok(())
    }

    pub(super) fn remove_on_quit(
        &self,
        cx: &App,
        mut run: impl FnMut(Command) -> Result<()> + 'static,
    ) {
        let copies = self.clone();
        cx.on_app_quit(move |_| {
            // GPUI gives asynchronous quit handlers only a short grace period.
            copies.remove_all(&mut run);
            async {}
        })
        .detach();
    }

    fn remove_all(&self, mut run: impl FnMut(Command) -> Result<()>) {
        let copies = std::mem::take(&mut *self.0.lock().expect("remote copies"));
        for (host, paths) in copies {
            let mut command = Command::new("ssh");
            command
                .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "--"])
                .args([&host, "rm", "-f", "--"])
                .args(paths);
            if let Err(error) = run(command) {
                log::warn!("could not remove remote attachments on {host}: {error:#}");
            }
        }
    }
}

/// Bound the whole SSH command, not just the connection attempt.
pub(super) fn run_cleanup_command(mut command: Command) -> Result<()> {
    const TIMEOUT: Duration = Duration::from_secs(10);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .context("start ssh")?;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().context("wait for ssh")? {
            if status.success() {
                return Ok(());
            }
            bail!("ssh exited with {status}");
        }
        if Instant::now() >= deadline {
            child.kill().context("kill timed-out ssh")?;
            child.wait().context("reap timed-out ssh")?;
            bail!("ssh timed out after {} seconds", TIMEOUT.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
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
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let remote = remote_path(&path, nanos);
        let (_, uploads) = self.attachment_draft_for(Some(owner));
        uploads.insert(
            path.clone(),
            Upload {
                host: host.clone(),
                state: UploadState::Copying(remote.clone()),
                modified: modified(&path),
            },
        );
        self.start_upload(owner.clone(), host, path, remote, cx);
    }

    fn start_upload(
        &self,
        owner: Selected,
        host: String,
        path: PathBuf,
        remote: String,
        cx: &mut Context<Self>,
    ) {
        let copying = {
            let (path, remote) = (path.clone(), remote.clone());
            let copies = self.composer.remote_copies.clone();
            cx.background_executor().spawn(async move {
                copies.copy_with(&host, &remote, || copy_to_host(&host, &path, &remote))
            })
        };
        cx.spawn(async move |this, cx| {
            let result = copying.await;
            let _ = this.update(cx, |this, cx| {
                this.finish_upload(&owner, &path, remote, result, cx)
            });
        })
        .detach();
    }

    /// Selection can change before the next render moves the old draft out
    /// of the composer. Route the copy to the draft that owns the file.
    pub(super) fn finish_upload(
        &mut self,
        owner: &Selected,
        path: &Path,
        remote: String,
        result: Result<()>,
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
        if !matches!(&upload.state, UploadState::Copying(target) if *target == remote) {
            return;
        }
        upload.state = match result {
            Ok(()) => UploadState::Copied(remote),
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
        Upload, UploadState, Uploads, WaitingSend, image_mime_type, message_paths, remote_path,
        take_copied,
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
            state: UploadState::Copying("/tmp/pi-desktop-uploads/9-shot.png".into()),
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
                state: UploadState::Copied("/tmp/pi-desktop-uploads/9-shot.png".into()),
            },
        );
        let sent = take_copied(&mut waiting, Some("aso"), &uploads);
        assert_eq!(typed(&sent), ["did the screenshot copy?", "and now?"]);
        assert!(waiting.is_empty());
        assert_eq!(
            message_paths(&sent[0].files, Some("aso"), &uploads).unwrap(),
            ["/tmp/pi-desktop-uploads/9-shot.png"]
        );

        // A failed copy ends the wait too; sending it then reports the failure.
        uploads.insert(
            shot.into(),
            Upload {
                host: "aso".into(),
                modified: None,
                state: UploadState::Failed("scp to aso: denied".into()),
            },
        );
        waiting.push_back(message("retry", &[shot]));
        let sent = take_copied(&mut waiting, Some("aso"), &uploads);
        assert_eq!(typed(&sent), ["retry"]);
        assert_eq!(
            message_paths(&sent[0].files, Some("aso"), &uploads).unwrap_err(),
            "Could not copy /tmp/pi-clipboard-1-2.png: scp to aso: denied"
        );

        // A session on this computer reads the file itself: nothing waits.
        uploads.insert(shot.into(), copying_to("aso"));
        waiting.push_back(message("local", &[shot]));
        assert_eq!(typed(&take_copied(&mut waiting, None, &uploads)), ["local"]);
    }

    #[test]
    fn copies_keep_a_safe_file_name_under_the_upload_dir() {
        assert_eq!(
            remote_path(Path::new("/home/me/My clip (1).mp4"), 42),
            "/tmp/pi-desktop-uploads/42-My_clip__1_.mp4"
        );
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
            upload(UploadState::Copied(
                "/tmp/pi-desktop-uploads/1-clip.mp4".into(),
            )),
        );
        assert_eq!(
            message_paths(&files, Some("aso"), &uploads).unwrap_err(),
            "/tmp/shot.png is not on aso"
        );
        uploads.insert(
            shot.clone(),
            upload(UploadState::Copying("/tmp/partial".into())),
        );
        assert_eq!(
            message_paths(&files, Some("aso"), &uploads).unwrap_err(),
            "/tmp/shot.png is still copying to aso"
        );
        uploads.insert(
            shot.clone(),
            upload(UploadState::Copied(
                "/tmp/pi-desktop-uploads/2-shot.png".into(),
            )),
        );
        assert_eq!(
            message_paths(&files, Some("aso"), &uploads).unwrap(),
            [
                "/tmp/pi-desktop-uploads/1-clip.mp4",
                "/tmp/pi-desktop-uploads/2-shot.png"
            ]
        );
        assert_eq!(
            message_paths(&files[..1], Some("agent-server"), &uploads).unwrap_err(),
            "/home/me/clip.mp4 was copied to aso; attach it again for this session on agent-server"
        );
        uploads.insert(
            clip.clone(),
            upload(UploadState::Failed("scp to aso: denied".into())),
        );
        assert_eq!(
            message_paths(&files[..1], Some("aso"), &uploads).unwrap_err(),
            "Could not copy /home/me/clip.mp4: scp to aso: denied"
        );
    }
}
