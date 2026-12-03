use serde_json::json;

use super::{Queue, file_query, history_step, queued_text, switch_draft};

#[test]
fn stop_takes_queued_messages_back_before_aborting() {
    let queued = Queue::from_update(&json!({
        "type": "queue_update",
        "steering": ["where's the button to make the password visible?"],
        "followUp": [],
    }));
    assert_eq!(
        queued.stop_commands(),
        [json!({"type": "clear_queue"}), json!({"type": "abort"})]
    );
    let empty =
        Queue::from_update(&json!({"type": "queue_update", "steering": [], "followUp": []}));
    assert_eq!(empty.stop_commands(), [json!({"type": "abort"})]);
    // pi's clear_queue response: the texts the composer gets back.
    let response = json!({"steering": ["check\nthe build", "repeat"], "followUp": ["repeat", "then summarize"]});
    assert_eq!(
        queued_text(&response),
        "check\nthe build\n\nrepeat\n\nrepeat\n\nthen summarize"
    );
}

#[test]
fn external_editor_draft_is_private_and_removed_on_close() {
    use std::os::unix::fs::PermissionsExt as _;
    let file = super::write_external_editor_file("Private draft").unwrap();
    let path = file.to_path_buf();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(path.extension().unwrap(), "md");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "Private draft");
    file.close().unwrap();
    assert!(!path.exists());
}

#[test]
fn external_editor_text_drops_one_final_newline_like_the_tui() {
    let file = super::write_external_editor_file("draft").unwrap();
    let edit =
        |script: &str| super::run_external_editor("sh", vec!["-c".into(), script.into()], &file);
    assert_eq!(
        edit("printf 'first\\nsecond\\n' > \"$0\"").unwrap(),
        "first\nsecond"
    );
    assert_eq!(
        edit("printf 'keep a blank line\\n\\n' > \"$0\"").unwrap(),
        "keep a blank line\n"
    );
    assert_eq!(edit("printf 'no newline' > \"$0\"").unwrap(), "no newline");
    assert!(edit("exit 3").unwrap_err().contains("exit status: 3"));
    file.close().unwrap();
}

#[test]
fn drafts_stay_with_their_session() {
    let mut drafts = std::collections::HashMap::new();
    let id = |s: &str| {
        Some(super::Selected {
            host: 0,
            session_id: s.into(),
        })
    };
    let draft = |text: &str| super::Draft {
        text: text.into(),
        ..Default::default()
    };
    // Typed in A, then B opens: B's composer is empty, A keeps its text.
    assert_eq!(
        switch_draft(&mut drafts, id("a"), id("b"), draft("fix it")).text,
        ""
    );
    // Back to A: its draft returns; B's empty text is not stored.
    assert_eq!(
        switch_draft(&mut drafts, id("b"), id("a"), draft(" ")).text,
        "fix it"
    );
    assert!(drafts.is_empty());
    // A resume passes through no session: the text is kept as A's draft.
    assert_eq!(
        switch_draft(&mut drafts, id("a"), None, draft("later")).text,
        ""
    );
    assert_eq!(
        switch_draft(&mut drafts, None, id("a"), draft("")).text,
        "later"
    );
    // Text typed with no session open goes to the session that opens.
    assert_eq!(
        switch_draft(&mut drafts, None, id("c"), draft("new")).text,
        "new"
    );
}

#[test]
fn drafts_with_the_same_session_id_on_different_hosts_stay_separate() {
    let mut drafts = std::collections::HashMap::new();
    let session = |host| {
        Some(super::Selected {
            host,
            session_id: "shared-session".into(),
        })
    };
    let draft = |text: &str, file: &str| super::Draft {
        text: text.into(),
        files: vec![file.into()],
        ..Default::default()
    };
    let first_visit = switch_draft(
        &mut drafts,
        session(0),
        session(1),
        draft("Hub notes", "hub.txt"),
    );
    assert!(first_visit.text.is_empty() && first_visit.files.is_empty());
    // Close the laptop session so both drafts are stored before reopening either one.
    switch_draft(
        &mut drafts,
        session(1),
        None,
        draft("Laptop notes", "laptop.txt"),
    );
    let hub = switch_draft(&mut drafts, None, session(0), super::Draft::default());
    assert_eq!(hub.text, "Hub notes");
    assert_eq!(hub.files, [std::path::PathBuf::from("hub.txt")]);
    let laptop = switch_draft(&mut drafts, session(0), session(1), hub);
    assert_eq!(laptop.text, "Laptop notes");
    assert_eq!(laptop.files, [std::path::PathBuf::from("laptop.txt")]);
}

#[test]
fn up_and_down_walk_prompt_history_and_return_to_an_empty_composer() {
    assert_eq!(history_step(3, None, true), Some(Some(2)));
    assert_eq!(history_step(3, Some(2), true), Some(Some(1)));
    assert_eq!(history_step(3, Some(0), true), Some(Some(0)));
    assert_eq!(history_step(3, Some(1), false), Some(Some(2)));
    assert_eq!(history_step(3, Some(2), false), Some(None));
    assert_eq!(history_step(3, None, false), None);
    assert_eq!(history_step(0, None, true), None);
}

#[test]
fn finds_an_at_file_token_after_existing_text() {
    assert_eq!(
        file_query("please read @src/main.rs"),
        Some((12, "src/main.rs"))
    );
    assert_eq!(file_query("no file token"), None);
    assert_eq!(file_query("@é"), None);
    assert_eq!(file_query("@éx"), Some((0, "éx")));
    assert_eq!(file_query("@éx "), None);
}
