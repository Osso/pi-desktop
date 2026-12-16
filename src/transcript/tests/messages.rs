use super::*;

#[test]
fn recorded_times_follow_message_blocks_and_updated_status_text() {
    let mut t = Transcript::default();
    t.load_attach_history(&json!({"messages":[
            {"role":"user","inputSource":"extension","content":"Agent note","timestamp":1000},
            {"role":"compactionSummary","summary":"Saved summary","timestamp":1500},
            {"role":"assistant","timestamp":3000,"content":[{"type":"thinking","thinking":"Checking"},{"type":"text","text":"Reply"}]}
        ]}));
    let status = |id, at| json!({"type":"custom","customType":"supervisor-status","id":id,"timestamp":at,"data":{"displayId":"review","message":id}});
    t.apply_attach_statuses(
        &json!({"data":{"entries":[status("older",2000),status("newest",4000)]}}),
    );
    assert_eq!(
        t.row_times(),
        &[Some(1000), Some(1500), Some(4000), Some(3000), Some(3000)]
    );
    t.apply(&json!({"type":"extension_ui_request","method":"notify","message":"No time"}));
    t.apply(&json!({"type":"compaction_start","reason":"threshold","timestamp":5000}));
    assert_eq!(&t.row_times()[5..], &[None, Some(5000)]);
    t.load_messages(&[]);
    assert_eq!(t.rows().len(), t.row_times().len());
}

#[test]
fn streamed_thinking_stops_at_the_next_block_and_never_times_history() {
    let mut t = Transcript::default();
    let message = assistant(json!([
        {"type":"thinking", "thinking":""},
        {"type":"thinking", "thinking":"First"},
        {"type":"thinking", "thinking":"Second"}
    ]));
    let update = |index, kind| {
        json!({"type":"message_update", "message":message,
        "assistantMessageEvent":{"type":kind,"contentIndex":index}})
    };
    t.apply_at(&update(1, "thinking_start"), 1000);
    t.apply_at(&update(1, "thinking_delta"), 1200);
    t.apply_at(&update(2, "thinking_start"), 3500);
    let first = Row::Thinking(
        "First".into(),
        ThinkingTime::Finished { elapsed_ms: 2500 },
        None,
    );
    assert_eq!(
        t.rows(),
        &[
            first.clone(),
            Row::Thinking(
                "Second".into(),
                ThinkingTime::Running { started_ms: 3500 },
                None
            ),
        ]
    );
    t.apply_at(&json!({"type":"message_end", "message":message}), 4300);
    assert_eq!(
        t.rows(),
        &[
            first,
            Row::Thinking(
                "Second".into(),
                ThinkingTime::Finished { elapsed_ms: 800 },
                None
            ),
        ]
    );
    t.load_messages(&[message]);
    assert_eq!(
        t.rows(),
        &[
            Row::Thinking("First".into(), ThinkingTime::Unknown, None),
            Row::Thinking("Second".into(), ThinkingTime::Unknown, None),
        ]
    );
}

#[test]
fn thinking_speed_tracks_the_current_block_not_the_reply() {
    let mut t = Transcript::default();
    let update = |speed: Value| {
        json!({"type":"message_update", "message":{
        "role":"assistant", "content":[{"type":"thinking", "thinking":"Checking", "tokensPerSecond":speed, "tokensPerSecondEstimated":true}]
    }, "assistantMessageEvent":{"type":"thinking_delta", "contentIndex":0}})
    };
    t.apply_at(&update(json!(17)), 1000);
    assert!(matches!(
        &t.rows()[0],
        Row::Thinking(
            _,
            _,
            Some(ThinkingSpeed {
                tokens_per_second: 17,
                estimated: true
            })
        )
    ));
    for invalid in [json!(null), json!(-1), json!("17")] {
        t.load_messages(&[update(invalid)["message"].clone()]);
        assert!(matches!(&t.rows()[0], Row::Thinking(_, _, None)));
    }
}

#[test]
fn narration_thinking_loads_as_assistant_text() {
    let mut t = Transcript::default();
    let narration = crate::narration::test_signature("narration");
    let thinking = crate::narration::test_signature("thinking");
    t.load_messages(&[json!({"role": "assistant", "content": [
        {"type": "thinking", "thinking": "Check the tests.", "thinkingSignature": thinking},
        {"type": "thinking", "thinking": "Both bugs are fixed.", "thinkingSignature": narration},
    ]})]);
    assert_eq!(
        t.rows(),
        &[
            Row::Thinking("Check the tests.".into(), Default::default(), None),
            Row::Text("Both bugs are fixed.".into())
        ]
    );
}

#[test]
fn mixed_content_keeps_blank_text_blocks_and_skips_unshown_blocks() {
    let content = json!([
        {"type":"text", "text":"first"}, {"type":"text", "text":""},
        {"type":"image"}, {"type":"thinking", "thinking":"hidden"},
        {"type":"text", "text":"last"}
    ]);
    assert_eq!(content_text(&content), "first\n\n[image]\nlast");
    assert_eq!(text_blocks(&content), "first\n\nlast");
}

#[test]
fn attaching_mid_reply_shows_the_partial_until_an_update_or_completion_replaces_it() {
    let partial = |text: &str| assistant(json!([{"type":"text","text":text}]));
    let mut transcript = Transcript::default();
    transcript.load_attach_history(
        &json!({"messages":[{"role":"user","content":"Count the shelves"}],
            "streamingMessage":partial("Cedar notebooks")}),
    );
    let prompt = Row::User("Count the shelves".into(), None);
    assert_eq!(
        transcript.rows(),
        [prompt.clone(), Row::Text("Cedar notebooks".into())]
    );
    for (kind, text) in [
        ("message_update", "Cedar notebooks and violet"),
        ("message_end", "Cedar notebooks and violet receipts."),
    ] {
        transcript.apply(&json!({"type":kind,"message":partial(text)}));
        assert_eq!(
            transcript.rows(),
            [prompt.clone(), Row::Text(text.to_owned().into())]
        );
    }
    transcript.apply(&json!({"type":"message_end","message":partial("Next reply")}));
    assert_eq!(transcript.rows().len(), 3);
}

#[test]
fn streaming_update_replaces_the_open_message_rows() {
    let mut t = Transcript::default();
    t.apply(&json!({"type": "message_start", "message": assistant(json!([]))}));
    let first = t.apply(&json!({"type": "message_update", "message": assistant(json!([{"type": "text", "text": "Hel"}]))}));
    let previous_frame = t.rows().to_vec();
    let second = t.apply(&json!({"type": "message_update", "message": assistant(json!([{"type": "text", "text": "Hello"}]))}));
    assert_eq!(previous_frame, [Row::Text("Hel".into())]);
    assert_eq!(
        first,
        vec![Splice {
            range: 0..0,
            count: 1
        }]
    );
    assert_eq!(
        second,
        vec![Splice {
            range: 0..1,
            count: 1
        }]
    );
    assert_eq!(t.rows(), &[Row::Text("Hello".into())]);
}

#[test]
fn a_user_message_shows_its_images_under_its_text() {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nfake");
    let mut t = Transcript::default();
    t.load_messages(&[json!({"role": "user", "content": [
        {"type": "text", "text": "can you also fix this"},
        {"type": "image", "data": png, "mimeType": "image/png"},
        {"type": "image", "data": "not base64!", "mimeType": "image/png"},
    ]})]);
    assert_eq!(t.rows().len(), 2);
    assert_eq!(t.rows()[0], Row::User("can you also fix this".into(), None));
    let Row::UserImage(image, _) = &t.rows()[1] else {
        panic!("expected an image row, got {:?}", t.rows()[1]);
    };
    assert_eq!(image.format, gpui_kit::ImageFormat::Png);
    assert!(image.bytes.starts_with(b"\x89PNG"));
}

#[test]
fn displayed_custom_messages_show_as_labelled_cards() {
    let mut t = Transcript::default();
    let custom = |event, content, display| json!({"type": event, "message": {"role": "custom", "customType": "loop", "content": content, "display": display}});
    feed(
        &mut t,
        &[
            custom("message_start", "", true),
            custom("message_update", "check", true),
        ],
    );
    assert!(t.rows().is_empty());
    feed(
        &mut t,
        &[
            custom("message_end", "check CI", true),
            custom("message_end", "hidden", false),
        ],
    );
    assert_eq!(
        t.rows(),
        &[Row::Custom(Box::new(
            crate::custom_message::CustomMessage {
                label: "Loop".into(),
                summary: "check CI".into(),
                body: String::new(),
            }
        ))]
    );
}
