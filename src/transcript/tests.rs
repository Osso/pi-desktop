use super::*;
use serde_json::json;

fn feed(transcript: &mut Transcript, lines: &[Value]) -> Vec<Splice> {
    lines
        .iter()
        .flat_map(|line| transcript.apply(line))
        .collect()
}

fn assistant(content: Value) -> Value {
    json!({"role": "assistant", "content": content})
}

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
            Row::Thinking("Check the tests.".into()),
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

fn tool_rows(t: &Transcript) -> Vec<&ToolRow> {
    t.rows()
        .iter()
        .filter_map(|row| match row {
            Row::Tool(tool) => Some(&**tool),
            _ => None,
        })
        .collect()
}

#[test]
fn tool_cards_carry_code_diff_and_arguments() {
    let mut t = Transcript::default();
    let diff = " 12 def test_parse():\n+15     assert calc.parse(\"4 * 5\") == 20";
    t.load_messages(&[
            assistant(json!([
                {"type": "toolCall", "id": "p1", "name": "pyrun_eval", "arguments": {"code": "\nr = cli.pytest('-v')\nprint(r)"}},
                {"type": "toolCall", "id": "e1", "name": "edit", "arguments": {"path": "test_calc.py", "edits": []}},
                {"type": "toolCall", "id": "w1", "name": "write", "arguments": {"path": "calc.py", "content": "def add(a, b):\n    return a + b\n"}},
                {"type": "toolCall", "id": "g1", "name": "manage_goal", "arguments": {"action": "set", "objective": "Fix calc"}},
            ])),
            json!({"role": "toolResult", "toolCallId": "e1", "toolName": "edit", "content": [{"type": "text", "text": "Successfully replaced 1 block(s)"}], "details": {"diff": diff}, "isError": false}),
        ]);
    let tools = tool_rows(&t);
    assert_eq!(tools[0].summary, "r = cli.pytest('-v') print(r)");
    assert_eq!(
        tools[0].generic_input(),
        Some("\nr = cli.pytest('-v')\nprint(r)")
    );
    assert_eq!(tools[1].details()["diff"], diff);
    assert_eq!(tools[2].summary, "calc.py");
    assert_eq!(
        tools[2].args["content"].as_str(),
        Some("def add(a, b):\n    return a + b\n")
    );
    assert_eq!(tools[3].summary, "Fix calc");
    let ask = json!({"blocking": true, "questions": [{"question": "Favourite colour?"}, {"question": "Size?"}]});
    assert_eq!(
        tool_summary("ask_questions", &ask),
        "Favourite colour? · Size?"
    );
    assert_eq!(
        tools[3].generic_input(),
        Some("{\n  \"action\": \"set\",\n  \"objective\": \"Fix calc\"\n}")
    );
}

#[test]
fn expanded_generic_input_follows_streamed_arguments() {
    let mut transcript = Transcript::default();
    for (event, args, expected) in [
        ("message_start", json!({"line": 1}), "{\n  \"line\": 1\n}"),
        ("message_update", json!({"line": 2}), "{\n  \"line\": 2\n}"),
        ("message_end", json!({"code": "print(2)"}), "print(2)"),
    ] {
        let message = assistant(
            json!([{"type":"toolCall", "id":"inspect", "name":"probe", "arguments":args}]),
        );
        transcript.apply(&json!({"type":event, "message":message}));
        assert_eq!(tool_rows(&transcript)[0].generic_input(), Some(expected));
    }
}

#[test]
fn a_result_with_a_diff_keeps_the_code_on_a_generic_tool_card() {
    let mut t = Transcript::default();
    let code = "print('show changes')";
    let call =
        json!({"type":"toolCall", "id":"p1", "name":"pyrun_eval", "arguments":{"code":code}});
    feed(
        &mut t,
        &[
            json!({"type":"message_end", "message":assistant(json!([call]))}),
            json!({"type":"tool_execution_end", "toolCallId":"p1", "isError":false,
                "result":{"content":[{"type":"text", "text":"updated"}], "details":{"diff":"-1 old\n+1 new"}}}),
        ],
    );
    let tool = tool_rows(&t)[0];
    assert_eq!(tool.generic_input(), Some(code));
    assert_eq!(tool.output, "updated");
}

#[test]
fn an_earlier_tool_card_keeps_its_output_after_a_live_update() {
    let mut t = Transcript::default();
    let call = json!({"type":"toolCall", "id":"r1", "name":"read", "arguments":{}});
    t.apply(&json!({"type":"message_end", "message":assistant(json!([call]))}));
    let partial = "first page\n".repeat(100);
    t.apply(&json!({"type":"tool_execution_update", "toolCallId":"r1",
            "partialResult":{"content":[{"type":"text", "text":partial}]}}));
    let earlier = t.rows().to_vec();
    t.apply(&json!({"type":"tool_execution_end", "toolCallId":"r1",
            "result":{"content":[{"type":"text", "text":"finished"}]}}));
    assert!(matches!(&earlier[..], [Row::Tool(tool)] if tool.output == partial));
    assert_eq!(tool_rows(&t)[0].output, "finished");
}

#[test]
fn streamed_edit_result_shows_the_applied_diff() {
    let mut t = Transcript::default();
    let call =
        json!({"type": "toolCall", "id": "e1", "name": "edit", "arguments": {"path": "a.rs"}});
    feed(
        &mut t,
        &[
            json!({"type": "message_end", "message": assistant(json!([call]))}),
            json!({"type": "tool_execution_end", "toolCallId": "e1", "isError": false,
                       "result": {"content": [{"type": "text", "text": "ok"}], "details": {"diff": "-1 a\n+1 b"}}}),
        ],
    );
    let lines = crate::worklog::edit_lines(tool_rows(&t)[0]);
    assert_eq!(crate::diff::stats(&lines), (1, 1));
    assert_eq!((&*lines[0].text, &*lines[1].text), ("a", "b"));
    assert_eq!(tool_rows(&t)[0].status, ToolStatus::Done);
}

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
    assert_eq!(
        transcript.typed_prompts(),
        ["fix the minimap", "check the handoff"]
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

#[test]
fn shell_commands_become_bash_cards_live_and_from_history() {
    let mut t = Transcript::default();
    let (id, splices) = t.start_shell("git status --short");
    assert_eq!(
        splices,
        vec![Splice {
            range: 0..0,
            count: 1
        }]
    );
    assert_eq!(tool_rows(&t)[0].status, ToolStatus::Running);
    t.apply(
        &json!({"type": "response", "command": "bash", "id": id, "success": true,
                        "data": {"output": " M calc.py\n", "exitCode": 0, "cancelled": false}}),
    );
    let (failing, _) = t.start_shell("false");
    t.apply(
        &json!({"type": "response", "command": "bash", "id": failing, "success": true,
                        "data": {"output": "", "exitCode": 1, "cancelled": false}}),
    );
    let tools = tool_rows(&t);
    assert_eq!(
        (tools[0].output.as_str(), tools[0].status),
        (" M calc.py\n", ToolStatus::Done)
    );
    assert_eq!(tools[0].summary, "git status --short");
    assert_eq!(tools[1].status, ToolStatus::Error);
    assert_eq!(crate::worklog::bash_result(tools[1]).1, Some(1));

    t.load_messages(&[
        json!({"role": "bashExecution", "command": "ls", "output": "calc.py", "exitCode": 0}),
    ]);
    let tools = tool_rows(&t);
    assert_eq!(tools.len(), 1);
    assert_eq!(
        (tools[0].name.as_str(), tools[0].output.as_str()),
        ("bash", "calc.py")
    );
    assert_eq!(tools[0].status, ToolStatus::Done);
}

#[test]
fn shell_replies_in_reverse_order_update_only_their_own_cards() {
    let mut t = Transcript::default();
    let (first, _) = t.start_shell("first");
    let (second, _) = t.start_shell("second");
    t.apply(
        &json!({"type":"response","command":"bash","id":second,"success":true,
            "data":{"output":"stopped","exitCode":143,"cancelled":true}}),
    );
    assert_eq!(tool_rows(&t)[0].status, ToolStatus::Running);
    t.apply(&json!({"type":"response","command":"bash","id":first,"success":false,"error":"Session closed"}));
    let tools = tool_rows(&t);
    assert_eq!(
        crate::worklog::bash_result(tools[0]),
        ("Session closed", None)
    );
    assert_eq!(
        crate::worklog::bash_result(tools[1]),
        ("stopped", Some(143))
    );
    assert!(tools.iter().all(|tool| tool.status == ToolStatus::Error));
}

#[test]
fn shell_cards_keep_truncation_and_the_reported_full_output_path() {
    let mut t = Transcript::default();
    let (id, _) = t.start_shell("list-files");
    let result = json!({"output":"last line", "exitCode":0, "truncated":true, "fullOutputPath":"/remote/run/full.log"});
    t.apply(&json!({"type":"response", "command":"bash", "id":id, "success":true, "data":result}));
    let check = |t: &Transcript| {
        let tools = tool_rows(t);
        assert_eq!(tools[0].output, "last line");
        assert_eq!(tools[0].details()["truncated"], true);
        assert_eq!(tools[0].details()["fullOutputPath"], "/remote/run/full.log");
    };
    check(&t);
    let mut history = result;
    history["role"] = json!("bashExecution");
    history["command"] = json!("list-files");
    t.load_messages(&[history]);
    check(&t);
}

#[test]
fn an_early_tool_result_waits_for_its_own_call_row() {
    let mut transcript = Transcript::default();
    feed(
        &mut transcript,
        &[
            json!({"type":"tool_execution_start", "toolCallId":"second", "toolName":"read", "startedAt":1000}),
            json!({"type":"tool_execution_end", "toolCallId":"second", "toolName":"read", "finishedAt":1120,
                "isError":true, "result":{"content":[{"type":"text","text":"not found"}]}}),
        ],
    );
    assert!(transcript.rows().is_empty());

    let call =
        |id, path| json!({"type":"toolCall", "id":id, "name":"read", "arguments":{"path":path}});
    let calls = json!([call("first", "present.txt"), call("second", "missing.txt")]);
    transcript.apply(&json!({"type":"message_end", "message":assistant(calls)}));
    let rows = tool_rows(&transcript);
    let [first, second] = rows.as_slice() else {
        panic!("expected two read calls")
    };
    assert_eq!(
        (first.id.as_str(), first.status, first.output.as_str()),
        ("first", ToolStatus::Pending, "")
    );
    assert_eq!(
        (second.id.as_str(), second.status, second.output.as_str()),
        ("second", ToolStatus::Error, "not found")
    );
    assert_eq!(
        (second.started_at, second.finished_at),
        (Some(1000), Some(1120))
    );
}

#[test]
fn streaming_turn_with_tool_call_builds_rows_in_order() {
    let mut t = Transcript::default();
    let user = json!({"role": "user", "content": "list files"});
    let call = json!({"type": "toolCall", "id": "call_1", "name": "bash", "arguments": {"command": "ls -la"}});
    feed(
        &mut t,
        &[
            json!({"type": "agent_start"}),
            json!({"type": "message_start", "message": user}),
            json!({"type": "message_end", "message": user}),
            json!({"type": "message_start", "message": assistant(json!([]))}),
            json!({"type": "message_update", "message": assistant(json!([{"type": "thinking", "thinking": "Need ls"}, {"type": "text", "text": "Let me"}]))}),
            json!({"type": "message_end", "message": assistant(json!([{"type": "thinking", "thinking": "Need ls"}, {"type": "text", "text": "Let me look."}, call]))}),
            json!({"type": "tool_execution_start", "toolCallId": "call_1", "toolName": "bash", "args": {"command": "ls -la"}, "startedAt": 1000}),
            json!({"type": "tool_execution_update", "toolCallId": "call_1", "partialResult": {"content": [{"type": "text", "text": "total 4"}]}}),
        ],
    );
    assert!(t.is_running());
    let running_tool = ToolRow {
        id: "call_1".into(),
        name: "bash".into(),
        summary: "ls -la".into(),
        output: "total 4".into(),
        status: ToolStatus::Running,
        args: json!({"command": "ls -la"}),
        started_at: Some(1000),
        ..Default::default()
    };
    assert_eq!(
        t.rows(),
        &[
            Row::User("list files".into(), None),
            Row::Thinking("Need ls".into()),
            Row::Text("Let me look.".into()),
            Row::Tool(Arc::new(running_tool.clone())),
        ]
    );

    let splices = feed(
        &mut t,
        &[
            json!({"type": "tool_execution_end", "toolCallId": "call_1", "result": {"content": [{"type": "text", "text": "total 4\nsrc"}], "details": {"fullOutputPath": "/tmp/out"}}, "isError": false, "startedAt": 1000, "finishedAt": 3500}),
            json!({"type": "message_start", "message": {"role": "toolResult", "toolCallId": "call_1", "content": [{"type": "text", "text": "total 4\nsrc"}], "isError": false}}),
            json!({"type": "message_start", "message": assistant(json!([]))}),
            json!({"type": "message_end", "message": assistant(json!([{"type": "text", "text": "Done."}]))}),
            json!({"type": "agent_end", "messages": []}),
            json!({"type": "agent_settled", "aborted": false}),
        ],
    );
    assert_eq!(
        splices[0],
        Splice {
            range: 3..4,
            count: 1
        }
    );
    assert_eq!(
        splices.last(),
        Some(&Splice {
            range: 4..4,
            count: 1
        })
    );
    assert!(!t.is_running());
    assert_eq!(
        t.rows()[3],
        Row::Tool(Arc::new(ToolRow {
            output: "total 4\nsrc".into(),
            status: ToolStatus::Done,
            details: Some(Arc::new(json!({"fullOutputPath": "/tmp/out"}))),
            finished_at: Some(3500),
            ..running_tool
        }))
    );
    assert_eq!(t.rows()[4], Row::Text("Done.".into()));
    assert_eq!(t.rows().len(), 5);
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
fn saved_read_results_keep_the_returned_image_and_caption() {
    let mut t = Transcript::default();
    t.load_messages(&[
            assistant(json!([{"type":"toolCall", "id":"pic", "name":"read", "arguments":{"path":"/remote/absent.png"}}])),
            json!({"role":"toolResult","toolName":"read","toolCallId":"pic","content":[
                {"type":"text","text":"Read image file [image/png]"},
                {"type":"image","mimeType":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jE1sAAAAASUVORK5CYII="}
            ]}),
        ]);
    let rows = tool_rows(&t);
    assert_eq!(rows[0].output, "Read image file [image/png]");
    assert_eq!(rows[0].images.len(), 1);
    assert_eq!(rows[0].images[0].format, gpui_kit::ImageFormat::Png);
    assert!(rows[0].images[0].bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn a_completed_tool_keeps_its_finish_time_in_either_timestamp_format() {
    let mut t = Transcript::default();
    for timestamp in [json!(7025), json!("1970-01-01T01:00:07.025+01:00")] {
        t.load_attach_history(&json!({"messages": [
            {"role":"assistant", "timestamp":5000, "content":[{"type":"toolCall", "id":"p", "name":"pyrun_eval", "arguments":{"code":"print(1)"}}]},
            {"role":"toolResult", "toolCallId":"p", "toolName":"pyrun_eval", "timestamp":timestamp, "content":[]}
        ]}));
        let tools = tool_rows(&t);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].finished_at, Some(7025), "timestamp: {timestamp}");
    }
}

#[test]
fn load_messages_pairs_tool_results_from_history() {
    let mut t = Transcript::default();
    t.push_notice("old", false);
    let messages = json!([
        {"role": "user", "content": [{"type": "text", "text": "read it"}, {"type": "image", "data": "x"}]},
        assistant(json!([{"type": "toolCall", "id": "c9", "name": "read", "arguments": {"path": "/etc/hosts"}}])),
        {"role": "toolResult", "toolCallId": "c9", "toolName": "read", "content": [{"type": "text", "text": "no such file"}], "details": {"truncation": null}, "isError": true, "timestamp": 7000},
    ]);
    let splices = t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": messages, "toolCallStarts": {"c9": 5000}}}));
    assert_eq!(
        splices,
        vec![Splice {
            range: 0..1,
            count: 2
        }]
    );
    assert_eq!(t.rows()[0], Row::User("read it".into(), None));
    assert_eq!(
        t.rows()[1],
        Row::Tool(Arc::new(ToolRow {
            id: "c9".into(),
            name: "read".into(),
            summary: "/etc/hosts".into(),
            formatted_args: Default::default(),
            output: "no such file".into(),
            images: vec![],
            status: ToolStatus::Error,
            args: json!({"path": "/etc/hosts"}),
            details: Some(Arc::new(json!({"truncation": null}))),
            started_at: Some(5000),
            finished_at: Some(7000),
        }))
    );
}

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
fn a_supervisor_wait_stays_shown_after_an_idle_compaction() {
    let mut t = Transcript::default();
    let status = |id: &str, message: &str, at: &str| {
        json!({"type": "custom", "customType": "supervisor-status", "id": id, "timestamp": at,
                "data": {"message": message, "displayId": id, "reviewAt": "2099-01-01T00:00:00.000Z"}})
    };
    let user = |text: &str, at: &str| {
        let ms = chrono_ms(at);
        json!({"role": "user", "content": text, "timestamp": ms})
    };
    // The 623b7b8c case: the wait at 19:24:58, an idle compaction at
    // 19:32:30 that keeps the turn from 19:20.
    t.apply(
        &json!({"type": "response", "command": "get_entries", "success": true, "data": {"entries": [
            status("e1", "Waiting: R88h122 was delivered", "2026-11-30T19:24:58.921Z"),
        ]}}),
    );
    let summary = json!({"role": "compactionSummary", "summary": "Earlier work",
            "tokensBefore": 9000, "timestamp": chrono_ms("2026-11-30T19:32:30.020Z")});
    t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": [
            summary.clone(),
            user("kept turn", "2026-11-30T19:20:00.000Z"),
        ]}}));
    let kinds = |t: &Transcript| -> Vec<String> {
        t.rows()
            .iter()
            .map(|row| match row {
                Row::Custom(card) => card.label.clone(),
                Row::User(text, _) => text.to_string(),
                Row::Supervisor {
                    message, review_at, ..
                } => {
                    format!("{message} {}", review_at.is_some())
                }
                other => format!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(
        kinds(&t),
        [
            "[compaction]",
            "kept turn",
            "Waiting: R88h122 was delivered true"
        ]
    );
    // The compaction kept no message: the latest line still shows.
    t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": [summary]}}));
    assert_eq!(
        kinds(&t),
        ["[compaction]", "Waiting: R88h122 was delivered true"]
    );
}

/// Unix milliseconds of an RFC 3339 time.
fn chrono_ms(at: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(at)
        .unwrap()
        .timestamp_millis()
}

#[test]
fn supervisor_status_lines_show_in_history_and_update_live() {
    let mut t = Transcript::default();
    let status = |id: &str, display: &str, message: &str, at: &str| {
        json!({"type": "custom", "customType": "supervisor-status", "id": id, "timestamp": at,
                "data": {"message": message, "displayId": display}})
    };
    let user = |text: &str, ms: i64| json!({"role": "user", "content": text, "timestamp": ms});
    // 2026-11-27T05:00:00Z is 1795755600 s.
    t.apply(
        &json!({"type": "response", "command": "get_entries", "success": true, "data": {"entries": [
            status("e0", "old", "compacted away", "2026-11-27T04:00:00.000Z"),
            status("e1", "d1", "Waiting for Supervisor…", "2026-11-27T05:00:30.000Z"),
            status("e2", "d1", "Continue.", "2026-11-27T05:00:40.000Z"),
        ]}}),
    );
    t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": [
            user("first", 1_795_755_600_000),
            user("second", 1_795_755_660_000),
        ]}}));
    let rows = |t: &Transcript| -> Vec<String> {
        t.rows()
            .iter()
            .map(|row| match row {
                Row::User(text, _) => text.to_string(),
                Row::Notice { text, .. } => text.clone(),
                Row::Supervisor { message, .. } => format!("[Supervisor] {message}"),
                other => format!("{other:?}"),
            })
            .collect()
    };
    assert_eq!(rows(&t), ["first", "[Supervisor] Continue.", "second"]);
    t.apply(&json!({"type": "entry_appended", "entry": status("e3", "d2", "Reviewing…", "2026-11-27T05:02:00.000Z")}));
    let mut done = status("e4", "d2", "Done.", "2026-11-27T05:02:10.000Z");
    done["data"]["reviewAt"] = json!("2026-11-27T05:07:10.000Z");
    t.apply(&json!({"type": "entry_appended", "entry": done}));
    // Only the latest line counts down: 5 min after 05:02:10.
    let countdowns: Vec<_> = t
        .rows()
        .iter()
        .filter_map(|row| match row {
            Row::Supervisor { review_at, .. } => Some(*review_at),
            _ => None,
        })
        .collect();
    assert_eq!(countdowns, [None, Some(1_795_756_030)]);
    assert_eq!(
        review_countdown(1_795_756_030, 1_795_755_730),
        "Next review in 5:00"
    );
    assert_eq!(
        review_countdown(1_795_756_030, 1_795_756_021),
        "Next review in 0:09"
    );
    assert_eq!(
        review_countdown(1_795_756_030, 1_795_756_031),
        "Review due…"
    );
    assert_eq!(
        rows(&t),
        [
            "first",
            "[Supervisor] Continue.",
            "second",
            "[Supervisor] Done."
        ]
    );
    // A later history load (compaction, /cwd) keeps every line, live ones too.
    t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": {"messages": [
            user("first", 1_795_755_600_000),
            user("second", 1_795_755_660_000),
            user("third", 1_795_755_780_000),
        ]}}));
    assert_eq!(
        rows(&t),
        [
            "first",
            "[Supervisor] Continue.",
            "second",
            "[Supervisor] Done.",
            "third"
        ]
    );
}

#[test]
fn reopening_keeps_the_countdown_on_the_most_recently_updated_group() {
    let mut t = Transcript::default();
    let messages = [json!({"role": "user", "content": "start", "timestamp": 1000})];
    t.load_messages(&messages);
    let review = "2099-01-01T00:00:00Z";
    for (id, group, message, ms) in [
        ("a1", "a", "First", 2000),
        ("b1", "b", "Second", 3000),
        ("a2", "a", "Updated", 4000),
    ] {
        t.apply(&json!({"type": "entry_appended", "entry": {"type": "custom", "customType": "supervisor-status", "id": id, "timestamp": ms, "data": {"displayId": group, "message": message, "reviewAt": review}}}));
    }
    let live = t.rows().to_vec();
    assert!(
        matches!(&live[1..], [Row::Supervisor { message: a, review_at: Some(_), .. }, Row::Supervisor { message: b, review_at: None, .. }] if a == "Updated" && b == "Second")
    );
    t.load_messages(&messages);
    assert_eq!(t.rows(), live);
    t.load_messages(&[]);
    assert_eq!(
        t.rows(),
        &live[1..2],
        "with no kept messages, retain only the latest update"
    );
}

#[test]
fn supervisor_history_uses_milliseconds_for_order_and_the_compaction_boundary() {
    let history = json!({"messages": [
        {"role": "user", "timestamp": 1250, "content": "first"},
        {"role": "user", "timestamp": 1750, "content": "second"}
    ]});
    let entries = json!({"success": true, "type": "response", "command": "get_entries", "data": {"entries": [
        {"type": "custom", "customType": "supervisor-status", "id": "old", "timestamp": 1249, "data": {"message": "compacted"}},
        {"type": "custom", "customType": "supervisor-status", "id": "kept", "timestamp": "1970-01-01T00:00:01.500Z", "data": {"message": "checking"}}
    ]}});
    for late_entries in [false, true] {
        let mut t = Transcript::default();
        if late_entries {
            t.load_attach_history(&history);
            t.apply_attach_statuses(&entries);
        } else {
            t.apply(&entries);
            t.apply(&json!({"type": "response", "command": "get_messages", "success": true, "data": history}));
        }
        let labels: Vec<_> = t
            .rows()
            .iter()
            .map(|row| match row {
                Row::User(text, _) => text.as_str(),
                Row::Supervisor { message, .. } => message.as_str(),
                _ => panic!("unexpected row: {row:?}"),
            })
            .collect();
        assert_eq!(
            labels,
            ["first", "checking", "second"],
            "late entries: {late_entries}"
        );
    }
}

#[test]
fn first_live_message_sets_the_status_boundary_after_an_empty_snapshot() {
    let mut t = Transcript::default();
    t.load_attach_history(&json!({"messages":[]}));
    let first = json!({"role":"user","timestamp":1000,"content":"start"});
    t.apply(&json!({"type":"message_end","message":first}));
    let entry = |id, time| json!({"type":"custom","customType":"supervisor-status","id":id,"timestamp":time,"data":{"message":id}});
    let past = entry("old", 999);
    let copper = entry("copper", 2000);
    let indigo = entry("indigo", 3000);
    for live in [&copper, &indigo] {
        t.apply(&json!({"type":"entry_appended","entry":live}));
    }
    let before = t.rows().to_vec();
    t.apply_attach_statuses(&json!({"success":true,"data":{"entries":[past,copper,indigo]}}));
    assert!(
        matches!(before.as_slice(), [Row::User(_, _), Row::Supervisor {message:a,..}, Row::Supervisor {message:b,..}] if a == "copper" && b == "indigo")
    );
    assert_eq!(t.rows(), before);
}

#[test]
fn empty_attach_status_reply_still_places_a_live_status_in_history() {
    let mut t = Transcript::default();
    t.load_attach_history(&json!({"messages": [
        {"role": "user", "content": "first", "timestamp": 1000},
        {"role": "user", "content": "second", "timestamp": 3000}
    ]}));
    t.apply(
        &json!({"type": "entry_appended", "entry": {"type": "custom",
            "customType": "supervisor-status", "id": "live", "timestamp": 2000,
            "data": {"message": "checking"}}}),
    );
    t.apply_attach_statuses(&json!({"success": true, "data": {"entries": []}}));
    assert!(
        matches!(t.rows(), [Row::User(first, _), Row::Supervisor { message, .. }, Row::User(second, _)]
            if first == "first" && message == "checking" && second == "second")
    );
}

#[test]
fn late_statuses_keep_an_empty_stream_between_earlier_and_later_reviews() {
    let prompt = json!({"role":"user","content":"start","timestamp":1000});
    let reply = |text: &str| json!({"role":"assistant","timestamp":2000,"content":[{"type":"text","text":text}]});
    let status = |id, at| json!({"type":"custom","customType":"supervisor-status","id":id,"timestamp":at,"data":{"message":id}});
    let early = status("Earlier", 1500);
    let late = status("Later", 2500);
    let entries = json!({"type":"response","command":"get_entries","success":true,"data":{"entries":[early,late]}});
    let mut live = Transcript::default();
    live.load_attach_history(&json!({"messages":[prompt]}));
    live.apply(&json!({"type":"message_start","message":{"role":"assistant","timestamp":2000,"content":[]}}));
    live.apply(&json!({"type":"entry_appended","entry":late}));
    live.apply_attach_statuses(&entries);
    live.apply(&json!({"type":"message_update","message":reply("partial")}));
    live.apply(&json!({"type":"message_end","message":reply("complete")}));
    let mut saved = Transcript::default();
    saved.apply(&entries);
    saved.load_messages(&[prompt, reply("complete")]);
    assert_eq!(live.rows(), saved.rows());
    assert!(
        matches!(live.rows(), [Row::User(_, _), Row::Supervisor {message:a,..}, Row::Text(text), Row::Supervisor {message:b,..}] if a == "Earlier" && text == "complete" && b == "Later")
    );
}

#[test]
fn attach_keeps_statuses_on_both_sides_of_a_hidden_final_message() {
    let mut t = Transcript::default();
    t.load_attach_history(&json!({"messages": [
        {"role": "user", "content": "build", "timestamp": 1000},
        {"role": "custom", "display": false, "timestamp": 3000}
    ]}));
    let entry = |id: &str, ms: i64| json!({"id": id, "type": "custom", "customType": "supervisor-status", "timestamp": ms, "data": {"message": id}});
    let changes = t.apply_attach_statuses(&json!({"success": true, "data": {"entries": [entry("Waiting", 2000), entry("Done", 4000)]}}));
    assert!(
        matches!(t.rows(), [Row::User(text, _), Row::Supervisor { message: first, .. }, Row::Supervisor { message: last, .. }] if text == "build" && first == "Waiting" && last == "Done"),
        "{:?}",
        t.rows()
    );
    assert_eq!(
        changes,
        [Splice {
            range: 1..1,
            count: 2
        }]
    );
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

#[test]
fn retry_notices_show_the_delay_announced_by_the_runtime() {
    for (delay_ms, seconds) in [
        (json!(750), "0.75"),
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
fn long_tool_arguments_are_truncated_on_a_char_boundary() {
    let summary = tool_summary("bash", &json!({"command": "é".repeat(250)}));
    assert_eq!(summary.chars().count(), SUMMARY_MAX_CHARS + 1);
    assert!(summary.ends_with('…'));
    let word = "猫".repeat(SUMMARY_MAX_CHARS - 2);
    let exact = format!("{word} é");
    for (suffix, expected) in [("\u{2003}", exact.clone()), ("\nnext", format!("{exact}…"))] {
        let command = format!("\t{word}\r\n  é{suffix}");
        assert_eq!(tool_summary("bash", &json!({"command": command})), expected);
    }
    assert_eq!(tool_summary("custom", &json!({"a": 1})), "{\"a\":1}");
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
