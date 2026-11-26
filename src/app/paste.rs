//! Paste (Ctrl+V) with an image on the clipboard: as in the TUI, the image goes to a
//! temp file and its path goes into the composer for the agent to read.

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
    /// Paste a clipboard image as a file path; false when the clipboard holds
    /// no image, so the composer pastes text as usual.
    pub(super) fn paste_image(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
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
                let text = path.display().to_string();
                self.pasted_images.0.push(path);
                self.input
                    .update(cx, |input, cx| input.insert(text, window, cx));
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

#[cfg(test)]
mod tests {
    use super::{PastedImages, save_pasted_image};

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
