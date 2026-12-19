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

fn prompt_cache_reply(text: &str, provider: &str, model: &str, usage: Value) -> Value {
    json!({
        "role": "assistant",
        "provider": provider,
        "model": model,
        "content": [{"type": "text", "text": text}],
        "usage": usage,
    })
}

fn prompt_cache_notice(from: &str, to: &str) -> Row {
    Row::Notice {
        text: format!("Warning: Prompt cache reuse dropped from {from} to {to} tokens."),
        error: false,
    }
}

fn prompt_cache_warnings(transcript: &Transcript) -> Vec<&str> {
    transcript
        .rows()
        .iter()
        .filter_map(|row| match row {
            Row::Notice { text, error: false }
                if text.starts_with("Warning: Prompt cache reuse dropped") =>
            {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect()
}

fn prompt_cache_rows(previous: Value, current: Value) -> Vec<Row> {
    let mut transcript = Transcript::default();
    for (text, usage) in [("before", previous), ("after", current)] {
        transcript.apply(&json!({
            "type": "message_end",
            "message": prompt_cache_reply(text, "proxy", "model", usage),
        }));
    }
    transcript.rows().to_vec()
}

#[test]
fn prompt_cache_warns_in_live_and_replayed_history_only_at_message_end() {
    let first = prompt_cache_reply(
        "first",
        "proxy",
        "model",
        json!({"cacheRead": 86_000.0, "input": 12.5, "cacheWrite": 4.0}),
    );
    let second = prompt_cache_reply(
        "second",
        "proxy",
        "model",
        json!({"cacheRead": 0.0, "input": 512.0, "cacheWrite": 0.0}),
    );
    let expected = [
        Row::Text("first".into()),
        Row::Text("second".into()),
        prompt_cache_notice("86.0k", "0"),
    ];

    let mut live = Transcript::default();
    live.apply(&json!({"type": "message_end", "message": first.clone()}));
    live.apply(&json!({"type": "message_update", "message": second.clone()}));
    assert_eq!(
        live.rows(),
        &[Row::Text("first".into()), Row::Text("second".into())]
    );
    live.apply(&json!({"type": "message_end", "message": second.clone()}));
    assert_eq!(live.rows(), expected.as_slice());

    let mut replay = Transcript::default();
    replay.load_messages(&[first, second]);
    assert_eq!(replay.rows(), expected.as_slice());
}

#[test]
fn prompt_cache_warning_names_upstream_host_change_in_live_and_history() {
    let reply = |text: &str, read: u64, upstream: Option<&str>| {
        let mut message = prompt_cache_reply(
            text,
            "proxy",
            "model",
            json!({"cacheRead": read, "input": 1}),
        );
        if let Some(upstream) = upstream {
            message["upstreamProvider"] = json!(upstream);
        }
        message
    };
    let messages = [
        reply("a", 224_300, Some("Wafer")),
        reply("b", 0, Some("DeepInfra")),
        reply("c", 90_000, Some("DeepInfra")),
        reply("d", 0, Some("DeepInfra")),
        reply("e", 90_000, None),
        reply("f", 0, Some("Wafer")),
        reply("g", 90_000, Some("")),
        reply("h", 0, Some("Wafer")),
    ];
    let expected = [
        "Warning: Prompt cache reuse dropped from 224.3k to 0 tokens (host changed: Wafer → DeepInfra).",
        "Warning: Prompt cache reuse dropped from 90.0k to 0 tokens.",
        "Warning: Prompt cache reuse dropped from 90.0k to 0 tokens.",
        "Warning: Prompt cache reuse dropped from 90.0k to 0 tokens.",
    ];

    let mut live = Transcript::default();
    for message in &messages {
        live.apply(&json!({"type": "message_end", "message": message}));
    }
    assert_eq!(prompt_cache_warnings(&live), expected);

    let mut replay = Transcript::default();
    replay.load_messages(&messages);
    assert_eq!(prompt_cache_warnings(&replay), expected);
}

#[test]
fn prompt_cache_thresholds_cover_complete_and_large_partial_drops() {
    let usage = |read: u64| json!({"cacheRead": read, "input": 1.0});
    let cases = [
        (86_000, 0, Some(("86.0k", "0"))),
        (100, 0, Some(("100", "0"))),
        (86_000, 43_000, Some(("86.0k", "43.0k"))),
        (86_000, 43_001, None),
        (8_192, 4_096, Some(("8.2k", "4.1k"))),
        (8_000, 4_000, None),
        (10_000, 5_904, None),
        (10_000, 20_000, None),
    ];
    for (previous, current, expected) in cases {
        let expected_rows: Vec<_> = [Row::Text("before".into()), Row::Text("after".into())]
            .into_iter()
            .chain(expected.map(|(from, to)| prompt_cache_notice(from, to)))
            .collect();
        assert_eq!(
            prompt_cache_rows(usage(previous), usage(current)),
            expected_rows,
            "previous {previous}, current {current}"
        );
    }
    assert_eq!(
        prompt_cache_rows(
            json!({"cacheRead": 10_000.0}),
            json!({"cacheRead": 0.0, "cacheWrite": 4_096.0})
        ),
        vec![
            Row::Text("before".into()),
            Row::Text("after".into()),
            prompt_cache_notice("10.0k", "0"),
        ]
    );
}

#[test]
fn prompt_cache_ignores_provider_model_and_missing_usage_changes() {
    let baseline = prompt_cache_reply(
        "before",
        "proxy",
        "model",
        json!({"cacheRead": 86_000, "input": 1}),
    );
    let dropped = || {
        prompt_cache_reply(
            "after",
            "proxy",
            "model",
            json!({"cacheRead": 0, "input": 1}),
        )
    };
    let without = |key: &str| {
        let mut message = dropped();
        message.as_object_mut().unwrap().remove(key);
        message
    };
    let changed = [
        prompt_cache_reply(
            "after",
            "other",
            "model",
            json!({"cacheRead": 0, "input": 1}),
        ),
        prompt_cache_reply(
            "after",
            "proxy",
            "other",
            json!({"cacheRead": 0, "input": 1}),
        ),
        without("provider"),
        without("model"),
    ];
    for after in changed {
        let mut transcript = Transcript::default();
        transcript.apply(&json!({"type": "message_end", "message": baseline.clone()}));
        transcript.apply(&json!({"type": "message_end", "message": after}));
        assert_eq!(
            transcript.rows(),
            &[Row::Text("before".into()), Row::Text("after".into())]
        );
    }

    let mut missing_baseline = baseline.clone();
    missing_baseline.as_object_mut().unwrap().remove("provider");
    let mut transcript = Transcript::default();
    transcript.apply(&json!({"type": "message_end", "message": missing_baseline}));
    transcript.apply(&json!({"type": "message_end", "message": dropped()}));
    assert_eq!(
        transcript.rows(),
        &[Row::Text("before".into()), Row::Text("after".into())]
    );

    for usage in [
        Value::Null,
        json!({}),
        json!({"input": 512.0, "cacheWrite": 64.0}),
        json!({"cacheRead": 0.0, "input": 0.0, "cacheWrite": 0.0}),
    ] {
        assert_eq!(
            prompt_cache_rows(json!({"cacheRead": 86_000, "input": 1}), usage),
            vec![Row::Text("before".into()), Row::Text("after".into())]
        );
    }

    let mut transcript = Transcript::default();
    for (text, usage) in [
        ("before", json!({"cacheRead": 86_000, "input": 1})),
        ("missing", Value::Null),
        ("after", json!({"cacheRead": 0.0, "input": 1})),
    ] {
        transcript.apply(&json!({
            "type": "message_end",
            "message": prompt_cache_reply(text, "proxy", "model", usage),
        }));
    }
    assert!(prompt_cache_warnings(&transcript).is_empty());
    assert_eq!(transcript.rows().len(), 3);
}

#[test]
fn prompt_cache_ignores_failed_requests() {
    for stop in ["error", "aborted"] {
        let mut transcript = Transcript::default();
        transcript.apply(&json!({
            "type": "message_end",
            "message": prompt_cache_reply(
                "before",
                "proxy",
                "model",
                json!({"cacheRead": 86_000, "input": 1}),
            ),
        }));
        let mut failed = prompt_cache_reply(
            "failed",
            "proxy",
            "model",
            json!({"cacheRead": 0.0, "input": 128.0}),
        );
        failed["stopReason"] = json!(stop);
        failed["errorMessage"] = json!("provider unavailable");
        transcript.apply(&json!({"type": "message_end", "message": failed}));
        transcript.apply(&json!({
            "type": "message_end",
            "message": prompt_cache_reply(
                "after",
                "proxy",
                "model",
                json!({"cacheRead": 0.0, "input": 1}),
            ),
        }));
        assert!(prompt_cache_warnings(&transcript).is_empty(), "{stop}");
        assert_eq!(
            transcript
                .rows()
                .iter()
                .filter(|row| matches!(row, Row::Text(_)))
                .count(),
            3
        );
    }
}

#[test]
fn prompt_cache_clears_across_compaction_and_history_reloads() {
    let baseline = prompt_cache_reply(
        "before",
        "proxy",
        "model",
        json!({"cacheRead": 86_000, "input": 1}),
    );
    let dropped = prompt_cache_reply(
        "after",
        "proxy",
        "model",
        json!({"cacheRead": 0.0, "input": 1}),
    );

    let mut compacted_summary = Transcript::default();
    compacted_summary.load_messages(&[
        baseline.clone(),
        json!({"role": "compactionSummary", "summary": "Earlier work", "tokensBefore": 9_000}),
        dropped.clone(),
    ]);
    assert!(prompt_cache_warnings(&compacted_summary).is_empty());
    assert_eq!(
        compacted_summary
            .rows()
            .iter()
            .filter(|row| matches!(row, Row::Text(_)))
            .count(),
        2
    );

    let mut compacted_live = Transcript::default();
    compacted_live.apply(&json!({"type": "message_end", "message": baseline.clone()}));
    compacted_live.apply(&json!({"type": "compaction_end", "reason": "manual", "aborted": false}));
    compacted_live.apply(&json!({"type": "message_end", "message": dropped.clone()}));
    assert!(prompt_cache_warnings(&compacted_live).is_empty());
    assert_eq!(
        compacted_live
            .rows()
            .iter()
            .filter(|row| matches!(row, Row::Text(_)))
            .count(),
        2
    );

    let mut reloaded = Transcript::default();
    reloaded.apply(&json!({"type": "message_end", "message": baseline}));
    reloaded.load_messages(&[dropped]);
    assert!(prompt_cache_warnings(&reloaded).is_empty());
    assert_eq!(reloaded.rows(), &[Row::Text("after".into())]);
}

/// Pi's history lists a compaction summary before the messages the compaction kept.
#[test]
fn prompt_cache_ignores_the_first_request_after_a_replayed_compaction() {
    let reply = |text: &str, read: u64, at: i64| {
        let mut message = prompt_cache_reply(
            text,
            "proxy",
            "model",
            json!({"cacheRead": read, "input": 1}),
        );
        message["timestamp"] = json!(at);
        message
    };
    let mut transcript = Transcript::default();
    transcript.load_messages(&[
        json!({"role": "compactionSummary", "summary": "Earlier work", "tokensBefore": 9_000, "timestamp": 3_000}),
        reply("kept", 200_000, 1_000),
        reply("kept dropped", 0, 1_500),
        reply("kept last", 236_977, 2_000),
        reply("after", 16_291, 4_000),
    ]);
    assert_eq!(
        prompt_cache_warnings(&transcript),
        ["Warning: Prompt cache reuse dropped from 200.0k to 0 tokens."],
        "kept messages still compare among themselves"
    );
}
