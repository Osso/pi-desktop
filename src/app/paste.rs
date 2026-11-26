//! Paste (Ctrl+V) with an image on the clipboard: as in the TUI, the image goes to a
//! temp file for the agent to read. The composer shows it as an attachment chip
//! (T3 Code's image thumbnails); sending appends the paths to the message, the
//! text the TUI would have put in its editor.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::*;

use super::ChatView;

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
                self.attachments.push(path.clone());
                self.pasted_images.0.push(path);
                cx.notify();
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

/// The message `text` with the attachment paths on their own lines after it.
pub(super) fn with_attachments(text: &str, attachments: &[PathBuf]) -> String {
    let paths = attachments.iter().map(|p| p.display().to_string());
    std::iter::once(text.to_owned())
        .filter(|t| !t.is_empty())
        .chain(paths)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::{PastedImages, save_pasted_image, with_attachments};
    use std::path::PathBuf;

    #[test]
    fn attachments_follow_the_message_text() {
        let images = [PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/b.png")];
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
