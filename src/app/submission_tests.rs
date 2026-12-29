use super::attach::{Upload, UploadState};
use super::{View, picker};
use crate::app::tests::{draw, open_chat};
use crate::server::SessionSummary;
use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

mod attachments;
mod commands;
mod detach;
mod drafts;
mod file_tokens;
mod pending;

fn submit_text(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<super::ChatView>,
    text: &str,
) {
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            chat.submit(window, cx);
        });
    })
    .unwrap();
}

fn pending_is_visible(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle) -> bool {
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.debug_bounds("pending-submission").is_some()
        || visual.debug_bounds("pending-steers").is_some()
}

fn fixture_file(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, name).expect("write attachment fixture");
    path
}

/// Supply an upload at the transfer boundary without launching ssh or scp.
fn simulate_upload(chat: &mut super::ChatView, path: &Path, state: UploadState) {
    chat.composer.files.push(path.to_owned());
    let host = chat.other_machine().expect("fixture machine is remote");
    chat.composer.uploads.insert(
        path.to_owned(),
        Upload {
            host,
            state,
            modified: None,
        },
    );
}

pub(super) fn switch_session_and_render(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<super::ChatView>,
    session_id: &str,
    runtime: &str,
) {
    let attach = chat.update(cx, |chat, cx| {
        chat.open_session(0, session_id, cx);
        assert!(chat.session.loading);
        let frames = chat.hosts.take_outbox(0);
        assert!(
            frames
                .iter()
                .all(|frame| frame["command"]["type"] != "prompt")
        );
        frames
            .into_iter()
            .find(|frame| frame["type"] == "attach_session")
            .expect("session switch requested attachment")
    });
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        let response = json!({"type": "response", "id": attach["id"],
        "command": "attach_session", "success": true, "data": {
            "mode": "control", "runtimeInstanceId": runtime, "firstSequence": 0,
            "snapshot": {"get_messages": {"messages": []}}
        }});
        for event in chat.hosts.receive(0, response) {
            chat.on_hub_event(0, event, cx);
        }
        assert!(!chat.session.loading);
        cx.notify();
    });
    draw(cx, window);
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert!(
        frames
            .iter()
            .all(|frame| frame["command"]["type"] != "prompt")
    );
}
