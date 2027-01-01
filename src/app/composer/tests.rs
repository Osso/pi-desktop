use serde_json::json;

use super::{Pending, Queue, history_step, queued_text, switch_draft};

#[test]
fn queue_sent_times_follow_original_message_indices() {
    let queue = Queue::from_update(&json!({
        "type": "queue_update",
        "steering": ["repeat", false, "repeat", "untimed", "invalid time", "missing time"],
        "steeringSentAtMs": [
            1_700_000_000_001_i64, 1_700_000_000_002_i64, 1_700_000_000_003_i64, null, "1700000000005"
        ],
        "followUp": ["repeat", null, "later", "fractional time"],
        "followUpSentAtMs": [1_700_000_000_010_i64, null, 1_700_000_000_012_i64, 1.5],
    }));
    assert_eq!(
        queue.pending().collect::<Vec<_>>(),
        [
            (Pending::Steer, "repeat".to_owned(), Some(1_700_000_000_001)),
            (Pending::Steer, "repeat".to_owned(), Some(1_700_000_000_003)),
            (Pending::Steer, "untimed".to_owned(), None),
            (Pending::Steer, "invalid time".to_owned(), None),
            (Pending::Steer, "missing time".to_owned(), None),
            (
                Pending::FollowUp,
                "repeat".to_owned(),
                Some(1_700_000_000_010)
            ),
            (
                Pending::FollowUp,
                "later".to_owned(),
                Some(1_700_000_000_012)
            ),
            (Pending::FollowUp, "fractional time".to_owned(), None),
        ]
    );

    let without_times = Queue::from_update(&json!({"followUp": ["later"]}));
    assert_eq!(
        without_times.pending().collect::<Vec<_>>(),
        [(Pending::FollowUp, "later".to_owned(), None)]
    );
}

#[test]
fn queue_updates_report_only_excess_copies_in_each_delivery_mode() {
    let previous = Queue::from_update(&json!({
        "steering": ["review", "build", "review"], "followUp": ["publish"]
    }));
    let next = Queue::from_update(&json!({
        "steering": ["build", "review", "review", "review", "check", "check"],
        "steeringSentAtMs": [1, 2, 3, 4, 5, 6],
        "followUp": ["review", "publish"],
        "followUpSentAtMs": [7, 8],
    }));
    assert_eq!(
        next.additions(&previous),
        [
            (false, "review"),
            (false, "check"),
            (false, "check"),
            (true, "review")
        ]
    );
    assert!(next.additions(&next).is_empty());
}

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
fn external_editor_reads_the_edited_draft_only_after_a_successful_exit() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("edited text.md");
    let draft = dir.path().join("composer draft.md");
    std::fs::write(&draft, "original draft").unwrap();

    // Stand in for an editor that replaces the draft at its final path argument.
    for (edited, expected) in [
        ("  café\n\nsecond line\n", "  café\n\nsecond line"),
        ("keep a blank line\n\n", "keep a blank line\n"),
        ("no newline", "no newline"),
    ] {
        std::fs::write(&source, edited).unwrap();
        let args = vec![source.to_str().unwrap().to_owned()];
        assert_eq!(
            super::run_external_editor("cp", args, &draft).unwrap(),
            expected
        );
    }

    // The file is still readable; the nonzero process status must take precedence.
    let error = super::run_external_editor("false", vec![], &draft).unwrap_err();
    assert_eq!(error, "External editor exited with exit status: 1");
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
