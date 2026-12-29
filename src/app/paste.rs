//! Paste (Ctrl+V) with an image on the clipboard: as in the TUI, the image goes to a
//! temp file for the agent to read. The composer shows it as an attachment chip
//! (T3 Code's image thumbnails); sending appends the paths to the message, the
//! text the TUI would have put in its editor. A session on another machine
//! cannot read those files: its prompts also carry the images as RPC
//! `ImageContent`, and the paths are those of the copies (see [`super::attach`]).

use std::path::{Path, PathBuf};

use base64::Engine as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::ChatView;
use super::attach::{self, WaitingSend};

/// Temp files of pasted images, removed when the app quits ([`ChatView::new`]).
#[derive(Default)]
pub(super) struct PastedImages(Vec<tempfile::TempPath>);

impl PastedImages {
    pub(super) fn owns(&self, file: &Path) -> bool {
        self.0.iter().any(|path| &**path == file)
    }

    pub(super) fn retain(&mut self, path: tempfile::TempPath) {
        self.0.push(path);
    }

    pub(super) fn remove_all(&mut self) {
        for path in self.0.drain(..) {
            if let Err(error) = path.close() {
                log::warn!("could not remove pasted image: {error}");
            }
        }
    }
}

/// Write `bytes` to a new `pi-clipboard-*.<extension>` file in `dir`.
fn save_pasted_image(
    dir: &Path,
    extension: &str,
    bytes: &[u8],
) -> std::io::Result<tempfile::TempPath> {
    super::temp_file::write_private_file(dir, "pi-clipboard-", extension, bytes)
}

impl ChatView {
    /// Paste a clipboard image as an attachment; false when the clipboard holds
    /// no image, so the composer pastes text as usual.
    pub(super) fn paste_image(&mut self, cx: &mut Context<Self>) -> bool {
        // GPUI reads text first; an image arrives only when the clipboard has no text.
        let Some(ClipboardEntry::Image(image)) = cx
            .read_from_clipboard()
            .and_then(|item| item.entries.into_iter().next())
        else {
            return false;
        };
        match save_pasted_image(
            &std::env::temp_dir(),
            image.format.extension(),
            &image.bytes,
        ) {
            Ok(path) => {
                let attachment = path.to_path_buf();
                self.composer.pasted_images.retain(path);
                self.attach_file_for(self.session.selected.clone().as_ref(), attachment, cx);
            }
            Err(error) => self.notice(
                format!("Could not save the pasted image: {error}"),
                true,
                cx,
            ),
        }
        true
    }
}

/// The attachments as RPC `ImageContent` (`{type, data, mimeType}`).
fn image_contents(
    attachments: &[PathBuf],
    email_store: Option<&Path>,
) -> Result<Vec<Value>, String> {
    // Mail images travel as files only, not a second time in the prompt.
    attachments
        .iter()
        .filter(|path| !email_store.is_some_and(|store| path.starts_with(store)))
        .filter_map(|path| attach::image_mime_type(path).map(|mime| (path, mime)))
        .map(|(path, mime)| {
            let bytes = std::fs::read(path)
                .map_err(|err| format!("Could not read {}: {err}", path.display()))?;
            let mut image = json!({"type": "image", "mimeType": mime});
            image["data"] = Value::String(base64::engine::general_purpose::STANDARD.encode(bytes));
            Ok(image)
        })
        .collect()
}

/// The `prompt` command for `text` and `images`.
pub(super) fn prompt_command(text: &str, images: Vec<Value>, behavior: &str) -> Value {
    let mut command = json!({"type": "prompt", "message": text, "streamingBehavior": behavior});
    if !images.is_empty() {
        command["images"] = images.into();
    }
    command
}

impl ChatView {
    /// The session's machine when it is not this computer.
    pub(super) fn other_machine(&self) -> Option<String> {
        self.selected_host()
            .filter(|h| !h.local)
            .map(|h| h.host_id.clone())
    }

    /// All recipients get attachment paths. Only remote main-session prompts need image bytes.
    fn prepare_message(&self, message: &WaitingSend) -> Result<(String, Vec<Value>), String> {
        let host = self.other_machine();
        let mut paths =
            attach::message_paths(&message.files, host.as_deref(), &self.composer.uploads)?;
        for (path, file) in paths.iter_mut().zip(&message.files) {
            if let Some(email) = crate::email_client::reference(file) {
                *path = format!("{email}\n{path}");
            }
        }
        let images = if host.is_some() && message.agent.is_none() {
            image_contents(&message.files, self.composer.emails.client.store.as_deref())?
        } else {
            Vec::new()
        };
        Ok((with_attachments(&message.typed, &paths), images))
    }

    /// Send `message`, whose copies have ended. When it cannot be sent (a
    /// copy failed, the hub is unreachable), a notice says why and the text
    /// and the files go back to the composer.
    pub(super) fn send_message(&mut self, message: WaitingSend, cx: &mut Context<Self>) {
        let sent = self.prepare_message(&message).and_then(|(text, images)| {
            self.composer.next_submission += 1;
            let id = format!("composer-{}", self.composer.next_submission);
            self.queue_prompt(&id, &text, images, &message)?;
            Ok((id, text))
        });
        match sent {
            Ok((id, text)) => {
                let steers = !message.follow_up && message.agent.is_none();
                // Before the flush, which can find out that the link has ended.
                let arrives_as = self.steer_arrives_as(&message, &text);
                self.composer.sending.push(super::composer::Submission {
                    arrives_as,
                    id,
                    owner: self.session.selected.clone(),
                    text,
                    message,
                });
                self.flush(cx);
                if steers && self.session.main.is_running() {
                    // A steer waits for the running tool call; move that call to a
                    // background job so the agent reads the steer now.
                    self.send(json!({"type": "detach_running_tool"}), cx);
                }
                self.scroller
                    .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
            }
            Err(error) => {
                match message.agent {
                    Some(_) => self.report_unsent_steer(&error, cx),
                    None => self.notice(error, true, cx),
                }
                self.restore_submission(message);
            }
        }
    }
}

/// The message `text` with the attachment paths on their own lines after it.
fn with_attachments(text: &str, paths: &[String]) -> String {
    if text.is_empty() {
        return paths.join("\n");
    }
    let mut message = text.to_owned();
    for path in paths {
        message.push('\n');
        message.push_str(path);
    }
    message
}

#[cfg(test)]
mod tests {
    use super::{PastedImages, image_contents, save_pasted_image, with_attachments};

    #[gpui_kit::test]
    fn pasting_text_and_an_image_sends_one_local_path_with_the_prompt(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use gpui_kit::{ClipboardItem, Image, ImageFormat};

        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| {
            chat.links.clear();
            chat.hosts.list[0].local = true;
            chat.hosts.take_outbox(0);
        });
        draw(cx, window);
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("Review this".into())));
        cx.simulate_keystrokes(window, "secondary-v");
        chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "Review this");
            assert!(chat.composer.files.is_empty());
        });

        let bytes = b"\x89PNG\r\n\x1a\npaste fixture";
        let image = Image::from_bytes(ImageFormat::Png, bytes.to_vec());
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
        cx.simulate_keystrokes(window, "secondary-v");
        let path = chat.read_with(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "Review this");
            let [path] = chat.composer.files.as_slice() else {
                panic!("expected one attachment")
            };
            assert!(
                chat.upload_state(path).is_none(),
                "local paste scheduled an upload"
            );
            assert!(
                std::fs::read(path).unwrap() == bytes,
                "pasted bytes changed"
            );
            path.clone()
        });
        cx.simulate_keystrokes(window, "enter");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(frames.len(), 1, "{frames:?}");
        let command = &frames[0]["command"];
        assert_eq!(command["type"], "prompt");
        assert_eq!(
            command["message"],
            format!("Review this\n{}", path.display())
        );
        assert!(command.get("images").is_none());
    }

    #[test]
    fn images_for_another_machine_travel_as_base64_content() {
        let path = save_pasted_image(&std::env::temp_dir(), "JpG", b"jpeg!").unwrap();
        let saved = path.to_path_buf();
        let images = image_contents(&[saved.with_extension("pdf"), saved.clone()], None).unwrap();
        path.close().unwrap();
        assert_eq!(
            images,
            [serde_json::json!({"type": "image", "data": "anBlZyE=", "mimeType": "image/jpeg"})]
        );
        assert!(
            image_contents(&[saved], None)
                .unwrap_err()
                .starts_with("Could not read")
        );
    }

    #[test]
    fn attachments_follow_the_message_text() {
        let images = ["/tmp/café chart.png".to_owned(), "/tmp/b.png".to_owned()];
        assert_eq!(
            with_attachments("Review:\n  both charts", &images),
            "Review:\n  both charts\n/tmp/café chart.png\n/tmp/b.png"
        );
        assert_eq!(
            with_attachments("", &images),
            "/tmp/café chart.png\n/tmp/b.png"
        );
        assert_eq!(with_attachments("hi", &[]), "hi");
    }

    #[test]
    fn pasted_images_are_saved_with_their_extension_and_removed_together() {
        let dir = std::env::temp_dir();
        let first = save_pasted_image(&dir, "png", b"\x89PNG one").unwrap();
        let second = save_pasted_image(&dir, "jpg", b"jpeg two").unwrap();
        assert_ne!(*first, *second);
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            first.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(first.extension().unwrap(), "png");
        assert_eq!(std::fs::read(&second).unwrap(), b"jpeg two");

        let paths = [first.to_path_buf(), second.to_path_buf()];
        PastedImages(vec![first, second]).remove_all();
        assert!(paths.iter().all(|p| !p.exists()));
    }
}
