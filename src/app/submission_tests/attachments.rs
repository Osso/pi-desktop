//! Attachment delivery, uploads, and file selection.

use super::*;
use crate::app::tests::apply_frame;

#[gpui_kit::test]
fn a_file_for_another_machine_is_stored_there_and_the_message_names_the_copy(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = fixture_file(dir.path(), "notes (1).txt");
    std::fs::write(&file, "hi").unwrap();
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
        chat.attach_files(std::slice::from_ref(&file), cx);
    });
    submit_text(cx, window, &chat, "Read this");
    cx.run_until_parked();
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let [store] = frames.as_slice() else {
        panic!("the message must wait for the copy: {frames:?}");
    };
    assert_eq!(store["type"], "write_session_file");
    assert_eq!(store["sessionId"], "s1");
    assert_eq!(store["name"], "notes (1).txt");
    assert_eq!(store["data"], "aGk=");
    let reply = json!({"type": "response", "command": "write_session_file", "id": store["id"],
        "success": true, "data": {"path": "/sessions/s1-files/notes.txt"}});
    apply_frame(&chat, cx, reply);
    cx.run_until_parked();
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let prompt = frames
        .iter()
        .find(|f| f["command"]["type"] == "prompt")
        .unwrap();
    assert_eq!(
        prompt["command"]["message"],
        "Read this\n/sessions/s1-files/notes.txt"
    );
}

#[gpui_kit::test]
fn files_for_another_machine_go_one_after_the_other(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    let dir = tempfile::tempdir().unwrap();
    let files = ["a.txt", "b.txt"].map(|name| fixture_file(dir.path(), name));
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
        chat.attach_files(&files, cx);
    });
    let mut names = Vec::new();
    for _ in &files {
        cx.run_until_parked();
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        let [store] = frames.as_slice() else {
            panic!("one file at a time: {frames:?}");
        };
        names.push(store["name"].as_str().unwrap().to_owned());
        let reply = json!({"type": "response", "command": "write_session_file", "id": store["id"],
            "success": true, "data": {"path": "/sessions/s1-files/x"}});
        apply_frame(&chat, cx, reply);
    }
    names.sort();
    assert_eq!(names, ["a.txt", "b.txt"]);
}

#[gpui_kit::test]
fn a_refused_or_too_large_copy_returns_the_message_to_the_composer(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let dir = tempfile::tempdir().unwrap();
    let small = fixture_file(dir.path(), "small.txt");
    let large = fixture_file(dir.path(), "large.bin");
    let sparse = std::fs::File::options().write(true).open(&large).unwrap();
    sparse.set_len(40 * 1024 * 1024 + 1).unwrap();
    for (file, reason) in [(&small, "disk quota"), (&large, "larger than 40 MiB")] {
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.composer.files.clear();
            chat.hosts.take_outbox(0);
            chat.attach_files(std::slice::from_ref(file), cx);
        });
        submit_text(cx, window, &chat, "Read this");
        cx.run_until_parked();
        for store in chat.update(cx, |chat, _| chat.hosts.take_outbox(0)) {
            assert_eq!(store["type"], "write_session_file");
            let reply = json!({"type": "response", "command": "write_session_file",
                "id": store["id"], "success": false, "error": "disk quota"});
            apply_frame(&chat, cx, reply);
        }
        cx.run_until_parked();
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "Read this");
            assert_eq!(chat.composer.files, [file.clone()]);
            let Some(UploadState::Failed(error)) = chat.upload_state(file) else {
                panic!("the copy did not fail");
            };
            assert!(error.contains(reason), "{error}");
            assert!(chat.hosts.take_outbox(0).is_empty());
        });
    }
}

#[gpui_kit::test]
fn an_accepted_screenshot_leaves_the_composer_without_waiting_for_transcript_delivery(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.composer
            .files
            .push(PathBuf::from("/tmp/fixture-shot.png"));
    });
    submit_text(cx, window, &chat, "screenshot");
    draw(cx, window);
    assert!(pending_is_visible(cx, window));
    let frame = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .into_iter()
        .find(|frame| frame["command"]["type"] == "prompt")
        .expect("screenshot submitted");
    assert_eq!(
        frame["command"]["message"],
        "screenshot\n/tmp/fixture-shot.png"
    );
    cx.simulate_keystrokes(window, "x");
    chat.update(cx, |chat, cx| {
        let response = json!({"type":"response", "id":frame["id"], "command":"session_rpc", "success":true,
            "data":{"response":{"type":"response", "command":"prompt", "id":frame["command"]["id"], "success":true}}});
        for event in chat.hosts.receive(0,response) { chat.on_hub_event(0,event,cx); }
        cx.notify();
    });
    draw(cx, window);
    assert!(!pending_is_visible(cx, window));
    chat.read_with(cx, |chat, cx| assert_eq!(chat.input.read(cx).value(), ""));
}

#[gpui_kit::test]
fn attachment_delivery_keeps_the_recipient_selected_at_submit(cx: &mut TestAppContext) {
    for (from, to) in [(Some("a"), Some("b")), (Some("a"), None), (None, Some("b"))] {
        let (window, chat) = open_chat(cx);
        let file = Path::new("notes.txt");
        let owner = chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.agents.load(&[
                json!({"id":"a","lifecycle":"running"}),
                json!({"id":"b","lifecycle":"running"}),
            ]);
            chat.select_agent(from.map(str::to_owned), cx);
            simulate_upload(chat, file, UploadState::Copying(1));
            chat.session.selected.clone().unwrap()
        });
        draw(cx, window);
        submit_text(cx, window, &chat, "Review");
        draw(cx, window);
        assert!(pending_is_visible(cx, window));
        chat.update(cx, |chat, cx| chat.select_agent(to.map(str::to_owned), cx));
        draw(cx, window);
        assert!(
            !pending_is_visible(cx, window),
            "another transcript shows the pending upload"
        );
        cx.simulate_keystrokes(window, "n o t e");
        chat.update(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "note");
            let before = chat.hosts.take_outbox(0);
            assert!(
                before
                    .iter()
                    .all(|f| f["command"]["type"] == "get_agent_messages")
            );
            chat.finish_upload(&owner, file, 1, Ok("/remote/notes.txt".into()), cx);
            let sent = chat.hosts.take_outbox(0);
            assert_eq!(sent.len(), 1);
            let command = &sent[0]["command"];
            assert_eq!(command["agentId"].as_str(), from);
            assert_eq!(
                command["type"],
                if from.is_some() {
                    "steer_agent"
                } else {
                    "prompt"
                }
            );
            assert_eq!(command["message"], "Review\n/remote/notes.txt");
        });
        draw(cx, window);
        assert!(!pending_is_visible(cx, window));
        chat.update(cx, |chat, cx| {
            chat.select_agent(from.map(str::to_owned), cx)
        });
        draw(cx, window);
        assert!(
            pending_is_visible(cx, window),
            "the recipient still awaits acknowledgement"
        );
    }
}

/// Linux only: macOS file systems reject names that are not UTF-8.
#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn a_local_attachment_never_substitutes_a_different_filename(cx: &mut TestAppContext) {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let dir = tempfile::tempdir().unwrap();
    let selected = dir.path().join(OsStr::from_bytes(b"report-\xff.txt"));
    std::fs::write(&selected, "selected report").unwrap();
    let other = fixture_file(dir.path(), "report-�.txt");
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.attach_files(std::slice::from_ref(&selected), cx);
    });
    submit_text(cx, window, &chat, "Read this report");
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        assert!(frames.is_empty(), "wrong file sent: {frames:?}");
        assert_eq!(chat.input.read(cx).value(), "Read this report");
        assert_eq!(chat.composer.files.as_slice(), std::slice::from_ref(&selected));
        assert!(chat.session.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text.contains("UTF-8"))));
        chat.remove_attachment(&selected, cx);
        chat.attach_files(std::slice::from_ref(&other), cx);
    });
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0]["command"]["message"],
        format!("Read this report\n{}", other.to_str().unwrap())
    );
}

#[gpui_kit::test]
fn restoring_a_rejected_message_keeps_each_attachment_once(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let first = PathBuf::from("overview.txt");
    let shared = PathBuf::from("notes.txt");
    let last = PathBuf::from("appendix.txt");
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.agents
            .load(&[json!({"id":"reader", "lifecycle":"running"})]);
        chat.select_agent(Some("reader".into()), cx);
        chat.attach_files(&[first.clone(), shared.clone()], cx);
        chat.hosts.take_outbox(0);
    });
    submit_text(cx, window, &chat, "Review");
    chat.update(cx, |chat, cx| {
        let request = chat.hosts.take_outbox(0).pop().unwrap();
        assert_eq!(request["command"]["type"], "steer_agent");
        chat.select_main(cx);
        chat.attach_files(&[last.clone(), shared.clone()], cx);
        chat.apply_rpc(json!({"type":"response", "command":"steer_agent", "id":request["command"]["id"], "success":false,"error":"agent stopped"}), cx);
        assert_eq!(chat.composer.files, [first, shared, last]);
    });
}

#[gpui_kit::test]
fn a_childs_acknowledgement_keeps_another_childs_upload_of_the_same_file(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let file = Path::new("notes.txt");
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(&[
            json!({"id":"a","lifecycle":"running"}),
            json!({"id":"b","lifecycle":"running"}),
        ]);
        chat.select_agent(Some("a".into()), cx);
        simulate_upload(chat, file, UploadState::Copied("/remote/first.txt".into()));
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    submit_text(cx, window, &chat, "First");
    let first = chat.update(cx, |chat, cx| {
        let frame = chat.hosts.take_outbox(0).pop().unwrap();
        assert_eq!(frame["command"]["agentId"], "a");
        chat.select_agent(Some("b".into()), cx);
        simulate_upload(chat, file, UploadState::Copying(2));
        chat.hosts.take_outbox(0);
        frame
    });
    submit_text(cx, window, &chat, "Second");
    chat.update(cx, |chat, cx| {
        assert!(chat.hosts.take_outbox(0).is_empty());
        chat.apply_rpc(json!({"type":"response", "command":"steer_agent", "id":first["command"]["id"], "success":true}), cx);
        let owner = chat.session.selected.clone().unwrap();
        chat.finish_upload(&owner, file, 2, Ok("/remote/second.txt".into()), cx);
        let sent = chat.hosts.take_outbox(0);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["command"]["agentId"], "b");
        assert_eq!(sent[0]["command"]["message"], "Second\n/remote/second.txt");
    });
}

#[gpui_kit::test]
fn a_remote_prompt_keeps_its_draft_until_the_image_can_be_read(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let notes = fixture_file(dir.path(), "notes.txt");
    let image = fixture_file(dir.path(), "chart.png");
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        simulate_upload(
            chat,
            &notes,
            UploadState::Copied("/remote/notes.txt".into()),
        );
        simulate_upload(
            chat,
            &image,
            UploadState::Copied("/remote/chart.png".into()),
        );
        chat.hosts.take_outbox(0);
    });
    std::fs::remove_file(&image).unwrap();
    cx.simulate_input(window, "Review both");
    cx.simulate_keystrokes(window, "enter");
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        assert!(chat.hosts.take_outbox(0).is_empty());
        assert_eq!(chat.input.read(cx).value(), "Review both");
        assert_eq!(chat.composer.files, [notes, image.clone()]);
        let error = format!("Could not read {}:", image.display());
        assert!(chat.session.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error: true } if text.starts_with(&error))));
    });
    std::fs::write(&image, b"chart.png").unwrap();
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1, "{frames:?}");
    let command = &frames[0]["command"];
    assert_eq!(command["type"], "prompt");
    assert_eq!(
        command["message"],
        "Review both\n/remote/notes.txt\n/remote/chart.png"
    );
    assert_eq!(
        command["images"],
        json!([{"type":"image", "mimeType":"image/png", "data":"Y2hhcnQucG5n"}])
    );
}

#[gpui_kit::test]
fn remote_child_uses_the_uploaded_image_after_the_local_file_is_removed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = fixture_file(dir.path(), "chart.png");
    let remote = "/remote/chart.png";
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents
            .load(&[json!({"id":"reader", "lifecycle":"running"})]);
        chat.select_agent(Some("reader".into()), cx);
        simulate_upload(chat, &file, UploadState::Copied(remote.into()));
        chat.hosts.take_outbox(0);
    });
    std::fs::remove_file(file).unwrap();
    draw(cx, window);
    submit_text(cx, window, &chat, "Read the chart");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1);
    let command = &frames[0]["command"];
    assert_eq!(command["type"], "steer_agent");
    assert_eq!(command["agentId"], "reader");
    assert_eq!(command["message"], "Read the chart\n/remote/chart.png");
    assert!(command.get("images").is_none());
}

#[gpui_kit::test]
fn file_picker_returns_to_the_session_that_opened_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = fixture_file(dir.path(), "A-only.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions.push(SessionSummary::from_value(&json!({
            "sessionId":"s2", "cwd":"/fixture", "status":"running", "owner":"server", "runtimeInstanceId":"r2"
        })).unwrap());
        chat.pick_attachments(cx);
    });
    switch_session_and_render(cx, window, &chat, "s2", "r2");
    cx.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    cx.run_until_parked();
    chat.read_with(cx, |chat, _| assert!(chat.composer.files.is_empty()));
    switch_session_and_render(cx, window, &chat, "s1", "r1");
    chat.read_with(cx, |chat, _| assert_eq!(chat.composer.files, [path]));
}

#[gpui_kit::test]
fn copies_finishing_on_either_side_of_a_draft_switch_stay_with_their_files(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    let before = Path::new("before.txt");
    let after = Path::new("after.txt");
    let owner = chat.update(cx, |chat, cx| {
        chat.links.clear();
        let owner = chat.session.selected.clone().unwrap();
        simulate_upload(chat, before, UploadState::Copying(1));
        simulate_upload(chat, after, UploadState::Copying(2));
        chat.leave_session(cx);
        chat.finish_upload(&owner, before, 1, Ok("/uploaded/first".into()), cx);
        owner
    });
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        chat.finish_upload(&owner, after, 2, Ok("/uploaded/second".into()), cx);
        assert!(chat.composer.files.is_empty());
    });
    switch_session_and_render(cx, window, &chat, "s1", "r1");
    submit_text(cx, window, &chat, "Both files");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let prompt = frames
        .iter()
        .find(|f| f["command"]["type"] == "prompt")
        .unwrap();
    assert_eq!(
        prompt["command"]["message"],
        "Both files\n/uploaded/first\n/uploaded/second"
    );
}

#[gpui_kit::test]
fn a_removed_upload_cannot_release_a_prompt_waiting_for_its_replacement(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    let file = Path::new("report.txt");
    let owner = chat.update(cx, |chat, cx| {
        chat.links.clear();
        simulate_upload(chat, file, UploadState::Copying(1));
        chat.remove_attachment(file, cx);
        simulate_upload(chat, file, UploadState::Copying(2));
        chat.session.selected.clone().unwrap()
    });
    submit_text(cx, window, &chat, "Use the replacement");
    chat.update(cx, |chat, cx| {
        chat.finish_upload(&owner, file, 1, Ok("/old/report.txt".into()), cx);
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|f| f["command"]["type"] == "prompt")
        );
        chat.finish_upload(&owner, file, 2, Ok("/new/report.txt".into()), cx);
        let frames = chat.hosts.take_outbox(0);
        let prompts: Vec<_> = frames
            .iter()
            .filter(|f| f["command"]["type"] == "prompt")
            .collect();
        assert_eq!(prompts.len(), 1);
        assert_eq!(
            prompts[0]["command"]["message"],
            "Use the replacement\n/new/report.txt"
        );
    });
}

#[gpui_kit::test]
fn a_picture_saved_again_after_its_copy_is_copied_again_before_sending(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let dir = tempfile::tempdir().unwrap();
    let shot = fixture_file(dir.path(), "shot.png");
    let copied_at = std::fs::metadata(&shot).unwrap().modified().unwrap();
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].host_id = "machine.invalid".into();
        simulate_upload(chat, &shot, UploadState::Copied("/remote/old.png".into()));
        chat.composer.uploads.get_mut(&shot).unwrap().modified = Some(copied_at);
        chat.hosts.take_outbox(0);
    });
    std::fs::write(&shot, "new picture").unwrap();
    let later = copied_at + std::time::Duration::from_secs(5);
    let file = std::fs::File::options().write(true).open(&shot).unwrap();
    file.set_modified(later).unwrap();

    submit_text(cx, window, &chat, "Look");
    let prompts = |chat: &mut super::super::ChatView| {
        let frames = chat.hosts.take_outbox(0).into_iter();
        frames
            .map(|frame| frame["command"].clone())
            .filter(|command| command["type"] == "prompt")
            .collect::<Vec<_>>()
    };
    chat.update(cx, |chat, cx| {
        assert!(
            prompts(chat).is_empty(),
            "the message waits for the new copy"
        );
        let UploadState::Copying(copy) = &chat.composer.uploads[&shot].state else {
            panic!("the changed picture is not copied again");
        };
        let copy = *copy;
        let owner = chat.session.selected.clone().unwrap();
        chat.finish_upload(&owner, &shot, copy, Ok("/remote/new.png".into()), cx);
        let sent = prompts(chat);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["message"], "Look\n/remote/new.png");
        assert_eq!(sent[0]["images"][0]["data"], "bmV3IHBpY3R1cmU=");
    });
}

#[gpui_kit::test]
fn sending_again_copies_a_file_whose_copy_failed(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let dir = tempfile::tempdir().unwrap();
    let shot = fixture_file(dir.path(), "shot.png");
    let saved_at = std::fs::metadata(&shot).unwrap().modified().unwrap();
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].host_id = "machine.invalid".into();
        simulate_upload(chat, &shot, UploadState::Failed("link lost".into()));
        chat.composer.uploads.get_mut(&shot).unwrap().modified = Some(saved_at);
    });
    submit_text(cx, window, &chat, "Look");
    chat.read_with(cx, |chat, _| {
        let state = &chat.composer.uploads[&shot].state;
        assert!(matches!(state, UploadState::Copying(_)));
        assert_eq!(chat.composer.waiting.len(), 1);
    });
}
