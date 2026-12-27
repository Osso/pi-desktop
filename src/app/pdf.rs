//! Open local PDFs directly. For remote sessions, open only a completed private copy.
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::*;
use reqwest::Url;
use tempfile::TempPath;

use super::{
    ChatView,
    image_view::{LinkOrigin, home_relative_path},
    linked_file::{remote_cat, ssh, ssh_destination},
};

impl ChatView {
    pub(super) fn open_pdf(
        &mut self,
        path: &str,
        origin: &LinkOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.open_pdf_with(path, origin, ssh(), window, cx) {
            show_error(error, window, cx);
        }
    }

    fn open_pdf_with(
        &mut self,
        path: &str,
        origin: &LinkOrigin,
        ssh: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let host = self.link_source(origin)?.host;
        if host.local {
            let url = local_pdf_url(path)?;
            cx.open_url(url.as_str());
            return Ok(());
        }
        let destination = ssh_destination(host, &self.hosts.accounts[host.account])?;
        let path = path.to_owned();
        let download = cx
            .background_executor()
            .spawn(async move { fetch_pdf(ssh, &destination, &path) });
        cx.spawn_in(window, async move |view, cx| {
            let result = download.await;
            let _ = view.update_in(cx, |chat, window, cx| match result {
                Ok(copy) => {
                    let url = Url::from_file_path(&copy).expect("absolute temporary file path");
                    chat.pdf_copies.push(copy);
                    cx.open_url(url.as_str());
                }
                Err(error) => show_error(error, window, cx),
            });
        })
        .detach();
        Ok(())
    }
}

fn local_pdf_url(path: &str) -> Result<Url> {
    let file = match home_relative_path(path) {
        Some(relative) => std::env::home_dir()
            .context("Could not find the home directory")?
            .join(relative),
        None => PathBuf::from(path),
    };
    Url::from_file_path(file)
        .ok()
        .context("Could not resolve the PDF path")
}

fn fetch_pdf(ssh: Command, destination: &str, path: &str) -> Result<TempPath> {
    let copy = tempfile::Builder::new()
        .prefix("pi-desktop-")
        .suffix(".pdf")
        .tempfile()?;
    let result = remote_cat(ssh, destination, path)
        .stdout(copy.as_file().try_clone()?)
        .output()
        .with_context(|| format!("fetch PDF from {destination}"))?;
    if !result.status.success() {
        bail!(
            "PDF transfer from {destination} failed ({}): {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        );
    }
    Ok(copy.into_temp_path())
}

fn show_error(error: anyhow::Error, window: &mut Window, cx: &mut App) {
    window.push_notification(
        Notification::error(format!("Could not open PDF: {error:#}")),
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::LinkOrigin;
    use crate::app::tests::open_chat;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};
    use reqwest::Url;
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command;

    #[gpui_kit::test]
    fn remote_pdf_opens_only_complete_remote_bytes(cx: &mut TestAppContext) {
        let (window, chat) = open_chat(cx);
        let fixture = tempfile::tempdir().unwrap();
        let local = tempfile::Builder::new()
            .prefix("owner's #1% ")
            .suffix(".pdf")
            .tempfile_in(std::env::home_dir().unwrap())
            .unwrap()
            .into_temp_path();
        std::fs::write(&local, b"local copy").unwrap();
        let path = format!("~//{}", local.file_name().unwrap().to_str().unwrap());
        // Run the received command in a separate directory, as the remote SSH user.
        let remote = fixture.path().join("remote");
        std::fs::create_dir(&remote).unwrap();
        let remote_file = remote.join(local.file_name().unwrap());
        std::fs::write(&remote_file, b"%PDF-1.4\nremote fixture").unwrap();
        for fail in [true, false] {
            let mut ssh = Command::new("/bin/sh");
            ssh.current_dir(&remote).args([
                "-c",
                if fail {
                    "printf partial; exit 17"
                } else {
                    "test \"$1\" = agent-server || exit 19; exec /bin/sh -c \"$2\""
                },
                "test-ssh",
            ]);
            cx.update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.open_pdf_with(&path, &LinkOrigin::Session, ssh, window, cx)
                        .unwrap();
                })
            })
            .unwrap();
            cx.run_until_parked();
            if fail {
                assert!(cx.opened_url().is_none());
                cx.update_window(window, |_, window, cx| {
                    assert_eq!(window.notifications(cx).len(), 1)
                })
                .unwrap();
            }
        }
        let opened = Url::parse(&cx.opened_url().unwrap())
            .unwrap()
            .to_file_path()
            .unwrap();
        assert_ne!(opened, local.to_path_buf());
        assert_eq!(std::fs::read(&opened).unwrap(), b"%PDF-1.4\nremote fixture");
        assert_eq!(
            std::fs::metadata(&opened).unwrap().permissions().mode() & 0o077,
            0
        );
        drop(chat);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            std::fs::metadata(&opened).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        assert_eq!(std::fs::read(&local).unwrap(), b"local copy");
        assert_eq!(
            std::fs::read(remote_file).unwrap(),
            b"%PDF-1.4\nremote fixture"
        );
    }
}
