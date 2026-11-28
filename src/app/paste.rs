//! Paste (Ctrl+V) with an image on the clipboard: as in the TUI, the image goes to a
//! temp file for the agent to read. The composer shows it as an attachment chip
//! (T3 Code's image thumbnails); sending appends the paths to the message, the
//! text the TUI would have put in its editor. A session on another machine
//! cannot read those files: its prompts also carry the images as RPC
//! `ImageContent`, and the paths are those of the copies (see [`super::attach`]).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::{ChatView, attach};

/// Temp files of pasted images, removed when the app quits ([`ChatView::new`]).
#[derive(Default)]
pub(super) struct PastedImages(Vec<PathBuf>);

impl PastedImages {
    pub(super) fn remove_all(&mut self) {
        for path in self.0.drain(..) {
            if let Err(error) = std::fs::remove_file(&path) {
                log::warn!("could not remove pasted image {}: {error}", path.display());
            }
        }
    }
}

/// Write `bytes` to a new `pi-clipboard-*.<extension>` file in `dir`.
fn save_pasted_image(dir: &Path, extension: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let path = dir.join(format!(
        "pi-clipboard-{}-{nanos}.{extension}",
        std::process::id()
    ));
    std::fs::write(&path, bytes)?;
    Ok(path)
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
                self.pasted_images.0.push(path.clone());
                self.attach_file(path, cx);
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

impl ChatView {
    /// The `prompt` for `typed` and the pending attachments. None (the
    /// attachments stay) when one cannot be sent.
    pub(super) fn prompt_command(
        &mut self,
        typed: &str,
        behavior: &str,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        let (text, images) = self.attachment_message(typed, cx)?;
        let mut command = json!({"type": "prompt", "message": text, "streamingBehavior": behavior});
        if !images.is_empty() {
            command["images"] = images.into();
        }
        Some(command)
    }

    /// The session's machine when it is not this computer.
    fn other_machine(&self) -> Option<String> {
        self.selected_host()
            .filter(|h| !h.local)
            .map(|h| h.host_id.clone())
    }

    /// Whether every attachment can be sent now; else a notice says why
    /// (e.g. a copy still running), so the typed text stays in the composer.
    pub(super) fn attachments_ready(&mut self, cx: &mut Context<Self>) -> bool {
        let host = self.other_machine();
        match attach::message_paths(&self.attachments, host.as_deref(), &self.uploads) {
            Ok(_) => true,
            Err(error) => {
                self.notice(error, true, cx);
                false
            }
        }
    }

    /// `typed` with the attachment paths after it (their copies for another
    /// machine), and for another machine the images as content. Takes the
    /// attachments; None (they stay) when one cannot be sent.
    pub(super) fn attachment_message(
        &mut self,
        typed: &str,
        cx: &mut Context<Self>,
    ) -> Option<(String, Vec<Value>)> {
        let host = self.other_machine();
        let images: Vec<PathBuf> = match host {
            Some(_) => self
                .attachments
                .iter()
                .filter(|p| attach::is_image(p))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        let message = attach::message_paths(&self.attachments, host.as_deref(), &self.uploads)
            .and_then(|paths| Ok((with_attachments(typed, &paths), image_contents(&images)?)));
        match message {
            Ok(message) => {
                for path in self.attachments.drain(..) {
                    self.uploads.remove(&path);
                }
                Some(message)
            }
            Err(error) => {
                self.notice(error, true, cx);
                None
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
        let images = image_contents(std::slice::from_ref(&path)).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            images,
            [serde_json::json!({"type": "image", "data": "anBlZyE=", "mimeType": "image/jpeg"})]
        );
        assert!(
            image_contents(&[path])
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
        assert_ne!(first, second);
        assert_eq!(first.extension().unwrap(), "png");
        assert_eq!(std::fs::read(&second).unwrap(), b"jpeg two");

        PastedImages(vec![first.clone(), second.clone()]).remove_all();
        assert!(!first.exists() && !second.exists());
    }
}
