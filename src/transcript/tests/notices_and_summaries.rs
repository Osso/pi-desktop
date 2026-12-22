use super::*;

#[test]
fn compaction_failure_notices_show_the_reason_with_one_prefix() {
    for reason in [
        "provider unavailable",
        "Compaction failed: provider unavailable",
    ] {
        let mut transcript = Transcript::default();
        transcript.apply(&json!({"type":"compaction_end", "reason":"manual", "aborted":false, "errorMessage":reason}));
        assert_eq!(
            transcript.rows(),
            &[Row::Notice {
                text: "Compaction failed: provider unavailable".into(),
                error: true
            }]
        );
    }
}

#[test]
fn a_branch_summary_shows_its_text_and_a_compaction_starts_collapsed() {
    let mut t = Transcript::default();
    feed(
        &mut t,
        &[
            json!({"type": "message_end", "message": {"role": "branchSummary", "summary": "Tried GAMMA", "fromId": "x"}}),
            json!({"type": "message_end", "message": {"role": "compactionSummary", "summary": "Earlier work", "tokensBefore": 9000}}),
        ],
    );
    assert_eq!(
        t.rows(),
        [
            Row::Notice {
                text: "[branch summary] Tried GAMMA".into(),
                error: false
            },
            Row::Custom(Box::new(CustomMessage {
                label: "[compaction]".into(),
                summary: "Compacted from 9.0k tokens".into(),
                body: "Earlier work".into(),
            })),
        ]
    );
}

#[test]
fn the_compaction_line_has_the_tui_token_counts_and_duration() {
    let message = json!({"tokensBefore": 182_400, "tokensAfter": 950,
            "keptFromPreviousContextTokens": 12_000, "durationMs": 3_450});
    assert_eq!(
        super::compaction_line(&message),
        "Compacted from 182.4k to 950 tokens; kept 12.0k tokens in 3.5s"
    );
}

#[test]
fn retry_notices_show_the_delay_announced_by_the_runtime() {
    for (delay_ms, seconds) in [
        (json!(750), "0.75"),
        (json!(750.0), "0.75"),
        (json!(1250), "1.25"),
        (json!(1250.5), "1.2505"),
        (json!(2000), "2"),
    ] {
        let mut transcript = Transcript::default();
        transcript.apply(
            &json!({"type":"auto_retry_start", "attempt":1, "maxAttempts":3,
                "delayMs":delay_ms, "errorMessage":"busy"}),
        );
        assert_eq!(
            transcript.rows(),
            &[Row::Notice {
                text: format!("Retry 1/3 in {seconds}s: busy"),
                error: true
            }]
        );
    }
}

#[test]
fn retry_completion_only_adds_a_notice_on_failure() {
    let mut transcript = Transcript::default();
    transcript.apply(&json!({"type":"auto_retry_end", "success":true, "attempt":1}));
    assert!(transcript.rows().is_empty());
    transcript.apply(&json!({"type":"auto_retry_end", "success":false, "attempt":3, "finalError":"provider unavailable"}));
    assert_eq!(
        transcript.rows(),
        &[Row::Notice {
            text: "Retries failed: provider unavailable".into(),
            error: true
        }]
    );
}

#[test]
fn failed_responses_and_assistant_errors_become_error_notices() {
    let mut t = Transcript::default();
    t.apply(&json!({"type": "response", "command": "prompt", "success": true}));
    t.apply(&json!({"type": "response", "command": "steer", "success": false, "error": "not streaming"}));
    t.apply(&json!({"type": "message_end", "message": {"role": "assistant", "content": [], "errorMessage": "429 rate limited"}}));
    t.apply(&json!({"type": "message_end", "message": {"role": "assistant", "content": [], "stopReason": "aborted", "errorMessage": "Agent run aborted"}}));
    assert_eq!(
        t.rows(),
        &[
            Row::Notice {
                text: "steer failed: not streaming".into(),
                error: true
            },
            Row::Notice {
                text: "429 rate limited".into(),
                error: true
            },
            Row::Notice {
                text: "Agent run aborted".into(),
                error: false
            },
        ]
    );
}

#[test]
fn applying_a_background_compaction_does_not_look_like_a_new_one() {
    let mut transcript = Transcript::default();
    transcript.apply(
        &json!({"type":"compaction_start", "reason":"threshold", "appliesBackgroundResult":true}),
    );
    assert_eq!(
        transcript.rows(),
        &[Row::Notice {
            text: "Background compaction applied".into(),
            error: false
        }]
    );
}
