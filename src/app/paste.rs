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
            .and_then(|item| item.entries().first().cloned())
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
                self.pasted_images.0.push(path);
                self.attach_file_for(self.selected.clone().as_ref(), attachment, cx);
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
fn image_contents(attachments: &[PathBuf]) -> Result<Vec<Value>, String> {
    attachments
        .iter()
        .map(|path| {
            let bytes = std::fs::read(path)
                .map_err(|err| format!("Could not read {}: {err}", path.display()))?;
            let mime = match path.extension().and_then(|e| e.to_str()) {
                Some("jpg" | "jpeg") => "image/jpeg",
                Some("gif") => "image/gif",
                Some("webp") => "image/webp",
                Some("bmp") => "image/bmp",
                _ => "image/png",
            };
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            Ok(json!({"type": "image", "data": data, "mimeType": mime}))
        })
        .collect()
}

/// The `prompt` command for `text` and `images`.
pub(super) fn prompt_command(text: String, images: Vec<Value>, behavior: &str) -> Value {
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

    /// `typed` with the paths of `files` after it (their copies for another
    /// machine), and for another machine the images as content.
    fn message_with(&self, typed: &str, files: &[PathBuf]) -> Result<(String, Vec<Value>), String> {
        let host = self.other_machine();
        let images: Vec<PathBuf> = match host {
            Some(_) => files
                .iter()
                .filter(|p| attach::is_image(p))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        let paths = attach::message_paths(files, host.as_deref(), &self.uploads)?;
        Ok((with_attachments(typed, &paths), image_contents(&images)?))
    }

    /// Send `message`, whose copies have ended. When it cannot be sent (a
    /// copy failed, the hub is unreachable), a notice says why and the text
    /// and the files go back to the composer.
    pub(super) fn send_message(&mut self, message: WaitingSend, cx: &mut Context<Self>) {
        let sent = self
            .message_with(&message.typed, &message.files)
            .and_then(|(text, images)| {
                self.next_submission += 1;
                let id = format!("composer-{}", self.next_submission);
                self.send_prompt(&id, text.clone(), images, message.follow_up, cx)?;
                Ok((id, text))
            });
        match sent {
            Ok((id, text)) => self.sending.push(super::composer::Submission {
                id,
                text,
                message,
                agent: self.child.as_ref().map(|c| c.id.clone()),
            }),
            Err(error) => {
                self.notice(error, true, cx);
                self.restore_submission(message);
            }
        }
    }
}

/// The message `text` with the attachment paths on their own lines after it.
pub(super) fn with_attachments(text: &str, paths: &[String]) -> String {
    std::iter::once(text.to_owned())
        .filter(|t| !t.is_empty())
        .chain(paths.iter().cloned())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::{PastedImages, image_contents, save_pasted_image, with_attachments};

    #[test]
    fn images_for_another_machine_travel_as_base64_content() {
        let path = save_pasted_image(&std::env::temp_dir(), "jpg", b"jpeg!").unwrap();
        let saved = path.to_path_buf();
        let images = image_contents(std::slice::from_ref(&saved)).unwrap();
        path.close().unwrap();
        assert_eq!(
            images,
            [serde_json::json!({"type": "image", "data": "anBlZyE=", "mimeType": "image/jpeg"})]
        );
        assert!(
            image_contents(&[saved])
                .unwrap_err()
                .starts_with("Could not read")
        );
    }

    #[test]
    fn attachments_follow_the_message_text() {
        let images = ["/tmp/a.png".to_owned(), "/tmp/b.png".to_owned()];
        assert_eq!(
            with_attachments("look", &images),
            "look\n/tmp/a.png\n/tmp/b.png"
        );
        assert_eq!(with_attachments("", &images[..1]), "/tmp/a.png");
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
