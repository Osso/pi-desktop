//! Open local PDFs directly. For other machines, open only a completed private copy.

use std::io::Write as _;

use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::{WindowExt as _, notification::Notification};
use gpui_kit::*;
use reqwest::Url;
use tempfile::TempPath;

use super::{ChatView, image_view::LinkOrigin};

impl ChatView {
    pub(super) fn open_pdf(
        &mut self,
        path: &str,
        origin: &LinkOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self.load_pdf(path, origin, window, cx) {
            show_error(error, window, cx);
        }
    }

    fn load_pdf(
        &mut self,
        path: &str,
        origin: &LinkOrigin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let file = self.linked_file(path, origin, cx)?;
        if let Some(path) = file.local_path() {
            ensure!(path.is_file(), "{} does not exist", path.display());
            let url = Url::from_file_path(path)
                .ok()
                .context("Could not resolve the PDF path")?;
            cx.open_url(url.as_str());
            return Ok(());
        }
        let executor = cx.background_executor().clone();
        let load = file.load(executor.clone());
        let copy = executor.spawn(async move { private_copy(&load.await?.data) });
        cx.spawn_in(window, async move |view, cx| {
            let result = copy.await;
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

fn private_copy(data: &[u8]) -> Result<TempPath> {
    let mut copy = tempfile::Builder::new()
        .prefix("pi-desktop-")
        .suffix(".pdf")
        .tempfile()?;
    copy.write_all(data)?;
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
    use crate::app::tests::{apply_frame, open_chat};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext};
    use reqwest::Url;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt as _;

    #[gpui_kit::test]
    fn a_remote_pdf_opens_a_private_copy_of_the_files_bytes(cx: &mut TestAppContext) {
        const PDF: &[u8] = b"%PDF-1.4\nremote \xff fixture";
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| chat.links.clear());
        for reply in [
            json!({"success": false, "error": {"code": "read_failed", "message": "Permission denied"}}),
            json!({"success": true, "data": {"mimeType": "application/pdf", "data": STANDARD.encode(PDF)}}),
        ] {
            cx.update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.open_pdf("/tmp/review.pdf", &LinkOrigin::Session, window, cx)
                })
            })
            .unwrap();
            let mut sent = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
            let request = sent.pop().unwrap();
            assert_eq!(request["type"], "read_session_file");
            assert_eq!(request["sessionId"], "s1");
            assert_eq!(request["path"], "/tmp/review.pdf");
            let failed = reply["success"] == false;
            let mut frame = reply;
            frame["type"] = json!("response");
            frame["id"] = request["id"].clone();
            apply_frame(&chat, cx, frame);
            cx.run_until_parked();
            assert_eq!(cx.opened_url().is_none(), failed);
            cx.update_window(window, |_, window, cx| {
                assert_eq!(
                    window.notifications(cx).len(),
                    1,
                    "only the failed read reports"
                )
            })
            .unwrap();
        }
        let opened = Url::parse(&cx.opened_url().unwrap())
            .unwrap()
            .to_file_path()
            .unwrap();
        assert_eq!(std::fs::read(&opened).unwrap(), PDF);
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
    }
}
