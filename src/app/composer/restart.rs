//! Unsent composer content that can survive a graceful restart.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{File, Permissions};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use gpui_kit::{App, Context, Window};
use serde::{Deserialize, Serialize};
use tempfile::TempPath;

use super::state::EditorSelections;
use super::{ChatView, Draft, Selected, merge_attachments};
use crate::app::attach::WaitingSend;
use crate::app::paste::PastedImages;

/// The caller supplies the key and stores the payload. Paths are local to this desktop.
#[derive(Debug, Deserialize, Serialize)]
pub(in crate::app) struct RestartDraft {
    text: String,
    selections: EditorSelections,
    files: Vec<Attachment>,
}

#[derive(Debug, Deserialize, Serialize)]
enum Attachment {
    // OsString preserves file names that cannot be represented as UTF-8.
    File(OsString),
    Paste(String),
}

impl ChatView {
    /// Read every draft without changing the editor, uploads or outstanding sends.
    /// The caller owns the private snapshot directory and its saved paste files.
    pub(in crate::app) fn capture_restart_drafts(
        &self,
        snapshot_dir: &Path,
        cx: &App,
    ) -> Result<Vec<(Option<Selected>, RestartDraft)>> {
        let mut copies = HashMap::new();
        let drafts = self
            .restart_drafts(cx)
            .into_iter()
            .filter(|(_, draft)| !draft.text.is_empty() || !draft.files.is_empty());
        let snapshot = drafts
            .map(|(owner, draft)| {
                let files = draft
                    .files
                    .into_iter()
                    .map(|path| {
                        snapshot_attachment(
                            path,
                            &self.composer.pasted_images,
                            snapshot_dir,
                            &mut copies,
                        )
                    })
                    .collect::<Result<_>>()?;
                let Draft {
                    text, selections, ..
                } = draft;
                Ok((
                    owner,
                    RestartDraft {
                        text,
                        selections,
                        files,
                    },
                ))
            })
            .collect::<Result<_>>()?;
        // On error, the temporary copies above are removed instead.
        for mut copy in copies.into_values() {
            copy.disable_cleanup(true);
        }
        Ok(snapshot)
    }

    fn restart_drafts(&self, cx: &App) -> HashMap<Option<Selected>, Draft> {
        let composer = &self.composer;
        let mut drafts: HashMap<_, Draft> = HashMap::new();
        for (owner, text) in &composer.composer_restores {
            drafts.entry(owner.clone()).or_default().append_text(text);
        }
        let interrupted = composer.interrupted.values().map(|entry| &entry.send);
        for send in composer
            .left_sends
            .iter()
            .chain(interrupted)
            .chain(&composer.sending)
        {
            let draft = drafts.entry(send.owner.clone()).or_default();
            append_waiting(draft, &send.message);
        }
        for (owner, saved) in &composer.drafts {
            let draft = drafts.entry(Some(owner.clone())).or_default();
            append_editor(draft, &saved.text, saved.selections.clone(), &saved.files);
        }
        let active = drafts.entry(composer.draft_owner.clone()).or_default();
        self.capture_active_editor(active, cx);
        drafts
    }

    fn capture_active_editor(&self, draft: &mut Draft, cx: &App) {
        for waiting in &self.composer.waiting {
            append_waiting(draft, waiting);
        }
        let input = self.input.read(cx);
        let files = &self.composer.files;
        if let Some(edit) = &self.summary.edit {
            append_editor(draft, edit.composer_draft(), Vec::new(), files);
        } else {
            append_editor(draft, &input.value(), input.selections(), files);
        }
    }

    /// Restore into a fresh view before attaching. The caller has already resolved
    /// the keys against this view's hosts. No outstanding prompt is sent again.
    pub(in crate::app) fn restore_restart_drafts(
        &mut self,
        drafts: &[(Option<Selected>, RestartDraft)],
        snapshot_dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let image_dir = std::env::temp_dir();
        let mut copies = HashMap::new();
        let drafts = drafts
            .iter()
            .map(|(owner, draft)| {
                Ok((
                    owner.as_ref(),
                    draft.load(snapshot_dir, &image_dir, &mut copies)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        for copy in copies.into_values() {
            self.composer.pasted_images.retain(copy);
        }
        for (owner, draft) in drafts {
            self.install_restart_draft(owner, draft, window, cx);
        }
        cx.notify();
        Ok(())
    }

    fn install_restart_draft(
        &mut self,
        owner: Option<&Selected>,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(owner) = owner {
            self.composer.drafts.insert(owner.clone(), draft);
        } else {
            self.composer.files = draft.files;
            self.set_draft_input(draft.text, draft.selections, window, cx);
        }
    }
}

impl RestartDraft {
    fn load(
        &self,
        snapshot_dir: &Path,
        image_dir: &Path,
        copies: &mut HashMap<String, TempPath>,
    ) -> Result<Draft> {
        let files = self.files.iter().map(|file| match file {
            Attachment::File(path) => Ok(PathBuf::from(path)),
            Attachment::Paste(name) => restore_paste(name, snapshot_dir, image_dir, copies),
        });
        let selections = self.selections.iter().filter(|(range, _)| {
            range.start <= range.end
                && self.text.is_char_boundary(range.start)
                && self.text.is_char_boundary(range.end)
        });
        Ok(Draft {
            text: self.text.clone(),
            selections: selections.cloned().collect(),
            files: files.collect::<Result<_>>()?,
            ..Draft::default()
        })
    }
}

fn append_waiting(draft: &mut Draft, waiting: &WaitingSend) {
    draft.append_text(&waiting.typed);
    append_files(draft, &waiting.files);
}

fn append_editor(
    draft: &mut Draft,
    text: &str,
    mut selections: EditorSelections,
    files: &[PathBuf],
) {
    if !text.is_empty() {
        let offset = if draft.text.is_empty() {
            0
        } else {
            draft.text.len() + 2
        };
        for (range, _) in &mut selections {
            *range = (range.start + offset)..(range.end + offset);
        }
        draft.append_text(text);
        draft.selections = selections;
    }
    append_files(draft, files);
}

fn append_files(draft: &mut Draft, files: &[PathBuf]) {
    draft.files = merge_attachments(std::mem::take(&mut draft.files), files.to_vec());
}

fn snapshot_attachment(
    path: PathBuf,
    pasted_images: &PastedImages,
    snapshot_dir: &Path,
    copies: &mut HashMap<PathBuf, TempPath>,
) -> Result<Attachment> {
    if !pasted_images.owns(&path) {
        return Ok(Attachment::File(path.into_os_string()));
    }
    if let Some(copy) = copies.get(&path) {
        return Ok(Attachment::Paste(copy_name(copy)?.to_owned()));
    }
    let copy = copy_private_paste(&path, snapshot_dir)?;
    let name = copy_name(&copy)?.to_owned();
    copies.insert(path, copy);
    Ok(Attachment::Paste(name))
}

fn copy_name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(OsStr::to_str)
        .with_context(|| format!("invalid restart paste file name: {}", path.display()))
}

fn restore_paste(
    name: &str,
    snapshot_dir: &Path,
    image_dir: &Path,
    copies: &mut HashMap<String, TempPath>,
) -> Result<PathBuf> {
    ensure!(
        Path::new(name).file_name() == Some(OsStr::new(name)),
        "invalid restart paste file name: {name:?}"
    );
    if let Some(copy) = copies.get(name) {
        return Ok(copy.to_path_buf());
    }
    let copy = copy_private_paste(&snapshot_dir.join(name), image_dir)?;
    let path = copy.to_path_buf();
    copies.insert(name.to_owned(), copy);
    Ok(path)
}

fn copy_private_paste(source: &Path, dir: &Path) -> Result<TempPath> {
    let mut input =
        File::open(source).with_context(|| format!("open pasted image {}", source.display()))?;
    let suffix = source.extension().map_or_else(OsString::new, |extension| {
        let mut suffix = OsString::from(".");
        suffix.push(extension);
        suffix
    });
    let mut copy = tempfile::Builder::new()
        .prefix("pi-clipboard-")
        .suffix(&suffix)
        .tempfile_in(dir)
        .with_context(|| format!("create private pasted image in {}", dir.display()))?;
    copy.as_file()
        .set_permissions(Permissions::from_mode(0o600))
        .with_context(|| format!("set private permissions on {}", copy.path().display()))?;
    std::io::copy(&mut input, copy.as_file_mut()).with_context(|| {
        format!(
            "copy pasted image {} to {}",
            source.display(),
            copy.path().display()
        )
    })?;
    copy.as_file()
        .sync_all()
        .with_context(|| format!("sync pasted image {}", copy.path().display()))?;
    Ok(copy.into_temp_path())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::*;
    use crate::app::attach::{Upload, UploadState};
    use crate::app::composer::Submission;
    use crate::app::tests::{draw, open_chat, open_test_window};

    fn selected(session_id: &str) -> Selected {
        Selected {
            host: 0,
            session_id: session_id.into(),
        }
    }

    fn show_draft(
        chat: &mut ChatView,
        owner: Selected,
        window: &mut Window,
        cx: &mut Context<ChatView>,
    ) {
        chat.session.selected = Some(owner);
        chat.swap_draft(window, cx);
    }

    fn capture(chat: &ChatView, dir: &Path, cx: &App) -> Vec<(Option<Selected>, RestartDraft)> {
        let drafts = chat.capture_restart_drafts(dir, cx).unwrap();
        // The caller remaps owner keys independently of the opaque payload.
        drafts
            .into_iter()
            .map(|(owner, draft)| {
                let payload = serde_json::to_string(&draft).unwrap();
                (owner, serde_json::from_str(&payload).unwrap())
            })
            .collect()
    }

    #[gpui_kit::test]
    fn restart_drafts_keep_owner_text_and_unicode_selection(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        let first = selected("s1");
        let next = selected("s2");
        let snapshot = cx
            .update_window(window, |_, window, cx| {
                chat.update(cx, |chat, cx| {
                    chat.set_draft_input("inactive".into(), Vec::new(), window, cx);
                    show_draft(chat, next.clone(), window, cx);
                    chat.set_draft_input("café ☕".into(), vec![(3..5, true)], window, cx);
                    chat.restore_to_composer("returned".into());
                    // A selection can change before render moves the editor to its new owner.
                    chat.session.selected = Some(first.clone());
                    let snapshot = capture(chat, dir.path(), cx);
                    assert_eq!(chat.input.read(cx).value(), "café ☕");
                    assert_eq!(chat.input.read(cx).selections(), vec![(3..5, true)]);
                    snapshot
                })
            })
            .unwrap();
        assert_eq!(snapshot.len(), 2);

        let (window, chat) = fresh_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.restore_restart_drafts(&snapshot, dir.path(), window, cx)
                    .unwrap();
                assert!(chat.session.selected.is_none());
                assert_eq!(chat.input.read(cx).value(), "");
                show_draft(chat, first, window, cx);
                assert_eq!(chat.input.read(cx).value(), "inactive");
                show_draft(chat, next, window, cx);
                let input = chat.input.read(cx);
                assert_eq!(input.value(), "returned\n\ncafé ☕");
                assert_eq!(input.selections(), vec![(13..15, true)]);
                assert_eq!(input.selected_value(), "é");
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn restart_drafts_recover_waiting_and_unconfirmed_without_sending(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pending.txt");
        std::fs::write(&file, "attachment").unwrap();
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        let waiting_owner = selected("s1");
        let sent_owner = selected("previous-session");
        let snapshot = chat.update(cx, |chat, cx| {
            chat.composer.uploads.insert(
                file.clone(),
                Upload {
                    host: "agent-server".into(),
                    state: UploadState::Copying("/remote/pending.txt".into()),
                },
            );
            chat.composer.waiting.push_back(WaitingSend {
                agent: None,
                typed: "waiting for upload".into(),
                files: vec![file.clone()],
                follow_up: false,
            });
            chat.composer.left_sends.push(Submission {
                id: "composer-1".into(),
                owner: Some(sent_owner.clone()),
                text: "sent to RPC".into(),
                message: WaitingSend {
                    agent: None,
                    typed: "sent to RPC".into(),
                    files: Vec::new(),
                    follow_up: true,
                },
            });
            let snapshot = capture(chat, dir.path(), cx);
            assert_eq!(chat.composer.waiting[0].typed, "waiting for upload");
            assert_eq!(chat.composer.left_sends[0].id, "composer-1");
            assert!(matches!(
                chat.upload_state(&file),
                Some(UploadState::Copying(_))
            ));
            snapshot
        });
        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                chat.session.selected = None;
                chat.swap_draft(window, cx);
                chat.restore_restart_drafts(&snapshot, dir.path(), window, cx)
                    .unwrap();
                assert!(chat.composer.drafts[&waiting_owner].uploads.is_empty());
                chat.hosts.list[0].local = true;
                show_draft(chat, sent_owner, window, cx);
                assert_eq!(chat.input.read(cx).value(), "sent to RPC");
                show_draft(chat, waiting_owner, window, cx);
                assert_eq!(chat.input.read(cx).value(), "waiting for upload");
                assert_eq!(chat.composer.files, [file]);
                assert!(!chat.composer_pending());
                assert!(chat.hosts.take_outbox(0).is_empty());
            });
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn restart_drafts_copy_pastes_before_cleanup_and_use_them_after_snapshot_removal(
        cx: &mut TestAppContext,
    ) {
        let original_dir = tempfile::tempdir().unwrap();
        let snapshot_dir = tempfile::tempdir().unwrap();
        let bytes = b"\x89PNG\r\n\x1a\nrestart fixture";
        let original = crate::app::temp_file::write_private_file(
            original_dir.path(),
            "fixture-",
            "png",
            bytes,
        )
        .unwrap();
        let original_path = original.to_path_buf();
        let (window, chat) = open_chat(cx);
        draw(cx, window);
        let snapshot = chat.update(cx, |chat, cx| {
            chat.composer.pasted_images.retain(original);
            chat.composer.files.push(original_path.clone());
            let snapshot = capture(chat, snapshot_dir.path(), cx);
            assert_eq!(chat.composer.files, [original_path.clone()]);
            assert_eq!(std::fs::read(&original_path).unwrap(), bytes);
            chat.composer.pasted_images.remove_all();
            snapshot
        });
        assert!(!original_path.exists());
        let [copy]: [PathBuf; 1] = std::fs::read_dir(snapshot_dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), bytes);
        assert_eq!(copy.metadata().unwrap().permissions().mode() & 0o777, 0o600);

        let (window, chat) = open_chat(cx);
        cx.update_window(window, |_, window, cx| {
            chat.update(cx, |chat, cx| {
                let owner = chat.session.selected.take().unwrap();
                chat.swap_draft(window, cx);
                chat.hosts.list[0].local = true;
                chat.restore_restart_drafts(&snapshot, snapshot_dir.path(), window, cx)
                    .unwrap();
                snapshot_dir.close().unwrap();
                show_draft(chat, owner, window, cx);
                let [restored] = chat.composer.files.as_slice() else {
                    panic!("expected one restored image")
                };
                let restored = restored.clone();
                assert_ne!(restored, copy);
                assert_eq!(restored.extension(), Some(OsStr::new("png")));
                assert_eq!(std::fs::read(&restored).unwrap(), bytes);
                assert_eq!(
                    restored.metadata().unwrap().permissions().mode() & 0o777,
                    0o600
                );
                chat.submit(window, cx);
                let frames = chat.hosts.take_outbox(0);
                assert_eq!(frames[0]["command"]["message"], restored.to_str().unwrap());
                chat.composer.pasted_images.remove_all();
                assert!(!restored.exists());
            });
        })
        .unwrap();
    }

    fn fresh_chat(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, Entity<ChatView>) {
        open_test_window(cx, |window, cx| {
            cx.new(|cx| ChatView::without_hub(None, window, cx))
        })
    }
}
