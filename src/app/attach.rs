//! Files attached with the composer's paperclip (a file picker), dropped on
//! the window, or pasted (see [`super::paste`]). A session on this computer
//! reads them at their paths. Another machine cannot: images travel in the
//! prompt as `ImageContent`, and every attached file is also copied there with
//! `scp` as soon as it is attached (a video can take a while), so the message
//! names the copy. The machine's host id is its ssh name, as for the hub.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use gpui_kit::*;

use super::ChatView;

/// The directory the copies go to on the other machine.
const UPLOAD_DIR: &str = "/tmp/pi-desktop-uploads";

/// The copy of an attached file on the machine it was attached for.
pub(super) struct Upload {
    pub host: String,
    pub state: UploadState,
}

pub(super) enum UploadState {
    Copying,
    Copied(String),
    Failed(String),
}

/// Copies by local path.
pub(super) type Uploads = HashMap<PathBuf, Upload>;

pub(super) fn is_image(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
    )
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
        .args(["-o", "BatchMode=yes", host, "mkdir", "-p", UPLOAD_DIR])
        .output()
        .context("start ssh")?;
    if !mkdir.status.success() {
        bail!(
            "ssh {host}: {}",
            String::from_utf8_lossy(&mkdir.stderr).trim()
        );
    }
    let copy = Command::new("scp")
        .args(["-q", "-o", "BatchMode=yes"])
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

/// The paths a message names for `files`: the local paths for this computer
/// (`host` None), else the copies on `host`. Err while a copy is running or
/// when it failed or went to another machine.
pub(super) fn message_paths(
    files: &[PathBuf],
    host: Option<&str>,
    uploads: &Uploads,
) -> Result<Vec<String>, String> {
    let Some(host) = host else {
        return Ok(files.iter().map(|p| p.display().to_string()).collect());
    };
    files
        .iter()
        .map(|path| {
            let name = path.display();
            match uploads.get(path) {
                Some(Upload { host: to, state }) if to == host => match state {
                    UploadState::Copied(remote) => Ok(remote.clone()),
                    UploadState::Copying => Err(format!("{name} is still copying to {host}")),
                    UploadState::Failed(error) => Err(format!("Could not copy {name}: {error}")),
                },
                Some(Upload { host: to, .. }) => Err(format!(
                    "{name} was copied to {to}; attach it again for this session on {host}"
                )),
                None => Err(format!("{name} is not on {host}")),
            }
        })
        .collect()
}

impl ChatView {
    /// The paperclip: pick files to attach.
    pub(super) fn pick_attachments(&mut self, cx: &mut Context<Self>) {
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
            let _ = this.update(cx, |this, cx| this.attach_files(&paths, cx));
        })
        .detach();
    }

    /// Attach `paths` (dropped or picked); folders are refused.
    pub(super) fn attach_files(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for path in paths {
            if path.is_dir() {
                self.notice(
                    format!("{} is a folder: attach files", path.display()),
                    true,
                    cx,
                );
            } else if !self.attachments.contains(path) {
                self.attach_file(path.clone(), cx);
            }
        }
    }

    /// Add one attachment; for a session on another machine, start its copy.
    pub(super) fn attach_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.attachments.push(path.clone());
        cx.notify();
        let Some(host) = self
            .selected_host()
            .filter(|h| !h.local)
            .map(|h| h.host_id.clone())
        else {
            return;
        };
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let remote = remote_path(&path, nanos);
        self.uploads.insert(
            path.clone(),
            Upload {
                host: host.clone(),
                state: UploadState::Copying,
            },
        );
        let copying = {
            let (host, path, remote) = (host.clone(), path.clone(), remote.clone());
            cx.background_executor()
                .spawn(async move { copy_to_host(&host, &path, &remote) })
        };
        cx.spawn(async move |this, cx| {
            let result = copying.await;
            let _ = this.update(cx, |this, cx| {
                // Removed or attached again for another machine meanwhile.
                if !this.uploads.get(&path).is_some_and(|u| u.host == host) {
                    return;
                }
                let state = match result {
                    Ok(()) => UploadState::Copied(remote),
                    Err(error) => {
                        let error = format!("{error:#}");
                        this.notice(
                            format!("Could not copy {}: {error}", path.display()),
                            true,
                            cx,
                        );
                        UploadState::Failed(error)
                    }
                };
                this.uploads.insert(path, Upload { host, state });
                cx.notify();
            });
        })
        .detach();
    }

    /// Remove attachment `ix` and its copy state.
    pub(super) fn remove_attachment(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.attachments.len() {
            let path = self.attachments.remove(ix);
            self.uploads.remove(&path);
            cx.notify();
        }
    }

    /// The copy state of an attachment, for its chip.
    pub(super) fn upload_state(&self, path: &Path) -> Option<&UploadState> {
        self.uploads.get(path).map(|u| &u.state)
    }
}

#[cfg(test)]
mod tests {
    use super::{Upload, UploadState, Uploads, is_image, message_paths, remote_path};
    use std::path::{Path, PathBuf};

    #[test]
    fn copies_keep_a_safe_file_name_under_the_upload_dir() {
        assert_eq!(
            remote_path(Path::new("/home/me/My clip (1).mp4"), 42),
            "/tmp/pi-desktop-uploads/42-My_clip__1_.mp4"
        );
        assert!(is_image(Path::new("/a/B.PNG")) && !is_image(Path::new("/a/b.mp4")));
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
            state,
        };
        uploads.insert(
            clip.clone(),
            upload(UploadState::Copied(
                "/tmp/pi-desktop-uploads/1-clip.mp4".into(),
            )),
        );
        uploads.insert(shot.clone(), upload(UploadState::Copying));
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
