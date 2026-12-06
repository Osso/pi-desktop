use super::*;

#[test]
fn dialog_requests_queue_until_answered_or_dismissed() {
    let mut t = Transcript::default();
    let lines = [
        json!({"type": "extension_ui_request", "id": "r1", "method": "confirm", "title": "Run rm?", "message": "sure"}),
        json!({"type": "extension_ui_request", "id": "r2", "method": "setStatus", "statusKey": "k", "statusText": "x"}),
        json!({"type": "extension_ui_request", "id": "r3", "method": "select", "title": "Approve bash?", "options": ["Allow once", "Deny"]}),
    ];
    assert!(feed(&mut t, &lines).is_empty(), "dialogs add no rows");
    assert_eq!(t.active_dialog().map(|d| d.title.as_str()), Some("Run rm?"));
    t.apply(&json!({"type": "extension_ui_dismiss", "id": "r1"}));
    assert_eq!(t.active_dialog().map(|d| d.id.as_str()), Some("r3"));
    t.close_dialog("r3");
    assert_eq!(t.active_dialog(), None);
}

#[test]
fn dialogs_open_at_attach_replace_the_queue() {
    let mut t = Transcript::default();
    feed(
        &mut t,
        &[
            json!({"type": "extension_ui_request", "id": "gone", "method": "confirm", "title": "Dismissed while away"}),
        ],
    );
    t.restore_dialogs(&[
            json!({"type": "extension_ui_request", "id": "s1", "method": "input", "title": "Ask secret", "placeholder": "Enter secret", "secret": true}),
            json!({"type": "extension_ui_request", "id": "s2", "method": "select", "title": "Approve?", "options": ["Allow", "Deny"]}),
        ]);
    let active = t.active_dialog().cloned();
    assert_eq!(
        active.map(|d| (d.id, d.title, d.kind)),
        Some((
            "s1".into(),
            "Ask secret".into(),
            crate::dialog::DialogKind::Input {
                placeholder: "Enter secret".into(),
                secret: true
            }
        ))
    );
    // A dismiss after the snapshot closes a restored dialog.
    t.apply(&json!({"type": "extension_ui_dismiss", "id": "s1"}));
    assert_eq!(t.active_dialog().map(|d| d.id.as_str()), Some("s2"));
    t.close_dialog("s2");
    assert_eq!(t.active_dialog(), None);
}

#[test]
fn questions_requests_queue_until_answered_or_dismissed() {
    let mut t = Transcript::default();
    let ask = |id: &str| json!({"type": "extension_ui_request", "id": id, "method": "questions", "questions": [{"question": "Q?"}]});
    assert!(
        feed(&mut t, &[ask("a"), ask("b")]).is_empty(),
        "questions add no rows"
    );
    assert_eq!(t.active_questions().map(|q| q.id.as_str()), Some("a"));
    t.apply(&json!({"type": "extension_ui_dismiss", "id": "a"}));
    assert_eq!(t.active_questions().map(|q| q.id.as_str()), Some("b"));
    t.close_questions("b");
    assert_eq!(t.active_questions(), None);
}

// A question answered while the link was down kept its form after the
// reattach: its `extension_ui_dismiss` went out before the new snapshot.
#[test]
fn a_reattach_drops_questions_asked_before_it() {
    let mut t = Transcript::default();
    t.apply(
        &json!({"type": "extension_ui_request", "id": "q1", "method": "questions",
            "toolCallId": "call-1", "questions": [{"question": "Deploy?"}]}),
    );
    t.restore_dialogs(&[]);
    assert_eq!(t.active_questions(), None);
    assert!(!t.asks_in_call("call-1"));
}

#[test]
fn a_question_the_supervisor_reviews_waits_for_the_sessions_own_answer() {
    let mut t = Transcript::default();
    t.apply(
        &json!({"type": "extension_ui_request", "id": "d1", "method": "questions",
            "blocking": true, "toolCallId": "call-1", "review": "supervisor",
            "questions": [{"question": "Check Ctrl+L?"}]}),
    );
    t.apply(&json!({"type": "extension_ui_update", "id": "d1", "review": "escalated"}));
    assert_eq!(t.active_questions().map(|q| q.id.as_str()), Some("d1"));
    assert!(t.asks_in_call("call-1"));
    assert!(!t.asks_in_call("call-2"));
    t.close_questions("d1");
    assert!(!t.asks_in_call("call-1"));
}
