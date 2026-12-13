use super::*;

#[test]
fn quoted_mailbox_events_without_a_sender_stay_as_incoming_text() {
    let body = r#"{"type":"multi_agent_terminal","agentId":"worker","eventKind":"detached_job_completed"}"#;
    for header in ["Example for the review:", "From:\n- agent:   "] {
        let text = format!("{header}\n\nMessage:\n{body}");
        let mut transcript = Transcript::default();
        transcript
            .load_messages(&[json!({"role":"user","inputSource":"extension","content":text})]);
        assert_eq!(transcript.rows(), &[Row::Incoming(text.into())]);
    }
}

#[test]
fn incomplete_mailbox_events_keep_the_sender_and_original_json() {
    for body in [
        r#"{"type":"multi_agent_terminal","eventKind":"detached_job_completed"}"#,
        r#"{"type":"multi_agent_terminal","agentId":"worker","eventKind":""}"#,
        r#"{"type":"supervisor_response","requestKind":"question","requestId":null}"#,
        r#"{"type":"supervisor_response","requestId":"q7","requestKind":"  "}"#,
    ] {
        let mut transcript = Transcript::default();
        transcript.load_messages(&[json!({"role":"user", "inputSource":"extension",
                "content":format!("From:\n- agent: worker\n\nMessage:\n{body}")})]);
        assert_eq!(
            transcript.rows(),
            &[Row::Incoming(format!("From worker:\n{body}").into())]
        );
    }
}

#[test]
fn mailbox_runtime_events_read_as_status_lines() {
    let mut t = Transcript::default();
    let mailbox = |body: &str| {
        json!({"type": "message_end", "message": {"role": "user", "inputSource": "extension",
                "content": [{"type": "text", "text": format!("From:\n- agent: 01a21fea\n\nMessage:\n{body}")}]}})
    };
    feed(
        &mut t,
        &[
            mailbox(
                r#"{"agentId":"01a21fea-face-726f","eventKind":"detached_job_completed","terminalRevision":2,"type":"multi_agent_terminal"}"#,
            ),
            mailbox(
                r#"{"type":"supervisor_response","requestId":"toolu_01XR","requestKind":"question","response":{"kind":"answer"},"answeredBy":"user"}"#,
            ),
        ],
    );
    assert_eq!(
        t.rows(),
        &[
            Row::Notice {
                text: "Background job 01a21fea finished".into(),
                error: false
            },
            Row::Notice {
                text: "user answered question toolu_01".into(),
                error: false
            },
        ]
    );
}

#[test]
fn windows_mailbox_headers_preserve_the_body_and_recognize_job_events() {
    let mailbox = |body| {
        json!({"role":"user", "inputSource":"extension",
            "content":format!("From:\r\n- agent: worker\r\n\r\nMessage:\r\n{body}")})
    };
    let mut transcript = Transcript::default();
    transcript.load_messages(&[
            mailbox("First line\r\nSecond line\n\nMessage:\nquoted text"),
            mailbox(r#"{"type":"multi_agent_terminal","agentId":"worker","eventKind":"detached_job_completed"}"#),
        ]);
    assert_eq!(
        transcript.rows(),
        &[
            Row::Incoming(
                "From worker:\nFirst line\r\nSecond line\n\nMessage:\nquoted text".into()
            ),
            Row::Notice {
                text: "Background job worker finished".into(),
                error: false
            },
        ]
    );
}

#[test]
fn extension_mailbox_messages_keep_sender_host_and_body() {
    let mut transcript = Transcript::default();
    transcript.load_messages(&[json!({
            "role": "user",
            "inputSource": "extension",
            "content": "From:\n- host: aso (reply with toHost and toSessionId)\n- session: session-4\n- agent: agent_2\n\nMessage:\nPlease review this change."
        })]);
    assert_eq!(
        transcript.rows(),
        &[Row::Incoming(
            "From agent_2 @ aso / session-4:\nPlease review this change.".into()
        )]
    );
}

// 2026-11-30: Up in the composer recalled an agent mailbox message as a prompt.
#[test]
fn prompt_recall_offers_typed_prompts_but_not_extension_messages() {
    let mut transcript = Transcript::default();
    transcript.load_messages(&[
            json!({"role": "user", "inputSource": "interactive", "content": "fix the minimap"}),
            json!({
                "role": "user",
                "inputSource": "extension",
                "content": "From:\n- session: 623b7b8c\n- agent: main\n\nMessage:\nR88h110 delivered."
            }),
            json!({"role": "user", "inputSource": "extension", "content": "Continue working toward this objective"}),
            json!({"role": "user", "content": "check the handoff"}),
        ]);
    assert!(
        transcript
            .typed_prompts()
            .eq(["fix the minimap", "check the handoff"])
    );
    assert_eq!(
        transcript.rows()[1],
        Row::Incoming("From main / 623b7b8c:\nR88h110 delivered.".into())
    );
}

// 2026-11-28: text the user typed into a child showed as "From main / <session>:".
// pi now records it in the child as an interactive user message.
#[test]
fn user_text_steered_into_a_child_shows_as_plain_user_text() {
    let mut transcript = Transcript::default();
    transcript.load_messages(&[json!({
        "role": "user",
        "inputSource": "interactive",
        "content": [{"type": "text", "text": "I think we can just drop `pi Desktop` text"}]
    })]);
    assert_eq!(
        transcript.rows(),
        &[Row::User(
            "I think we can just drop `pi Desktop` text".into(),
            None
        )]
    );
}
