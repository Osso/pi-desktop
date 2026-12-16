use super::*;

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
fn read_card_count_follows_replaced_output_without_changing_earlier_snapshots() {
    let mut t = Transcript::default();
    let call = json!({"type":"toolCall", "id":"r1", "name":"read", "arguments":{}});
    t.apply(&json!({"type":"message_end", "message":assistant(json!([call]))}));
    let finish = |text: &str| {
        json!({"type":"tool_execution_end", "toolCallId":"r1",
        "result":{"content":[{"type":"text", "text":text}]}})
    };
    let label = |tool: &ToolRow| crate::worklog::meta(tool, 0).remove(0).0;
    t.apply(&finish("first\r\n\r\nthird\n"));
    assert_eq!(label(tool_rows(&t)[0]), "3 lines");
    let earlier = t.rows().to_vec();
    t.apply(&finish("replacement"));
    assert_eq!(label(tool_rows(&t)[0]), "1 line");
    assert!(matches!(&earlier[..], [Row::Tool(tool)] if label(tool) == "3 lines"));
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
    let (lines, counts) = crate::worklog::edit_preview(tool_rows(&t)[0]);
    assert_eq!(counts, (1, 1));
    assert_eq!((lines[0].text, lines[1].text), ("a", "b"));
    assert_eq!(tool_rows(&t)[0].status, ToolStatus::Done);

    let labels = |tool: &ToolRow| {
        crate::worklog::meta(tool, 0)
            .into_iter()
            .map(|(label, _)| label)
            .collect::<Vec<_>>()
    };
    assert_eq!(labels(tool_rows(&t)[0]), ["+1", "−1"]);
    let earlier = t.rows().to_vec();
    t.apply(&json!({"type":"tool_execution_end", "toolCallId":"e1",
        "result":{"details":{"diff":"+1 first\n+2 second"}}}));
    assert_eq!(labels(tool_rows(&t)[0]), ["+2", "−0"]);
    let (lines, counts) = crate::worklog::edit_preview(tool_rows(&t)[0]);
    assert_eq!(counts, (2, 0));
    assert_eq!((lines[0].text, lines[1].text), ("first", "second"));
    assert!(matches!(&earlier[..], [Row::Tool(tool)] if labels(tool) == ["+1", "−1"]));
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
            Row::Thinking("Need ls".into(), Default::default(), None),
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
            read_lines: Default::default(),
            change_counts: Default::default(),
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
fn a_reattached_running_turn_resumes_only_its_unfinished_calls() {
    let mut t = Transcript::default();
    t.load_attach_history(&json!({"messages": [
        {"role":"user", "timestamp":1000, "content":"first"},
        {"role":"assistant", "timestamp":2000, "content":[{"type":"toolCall", "id":"old", "name":"bash", "arguments":{"command":"true"}}]},
        {"role":"user", "timestamp":3000, "content":"second"},
        {"role":"assistant", "timestamp":5000, "content":[
            {"type":"toolCall", "id":"done", "name":"read", "arguments":{"path":"/a"}},
            {"type":"toolCall", "id":"eval", "name":"pyrun_eval", "arguments":{"code":"wait()"}}]},
        {"role":"toolResult", "toolCallId":"done", "toolName":"read", "timestamp":5200, "content":[]}
    ], "toolCallStarts": {"old": 2000, "done": 5000, "eval": 5000}}));
    let splices = t.resume_running_calls();
    assert_eq!(
        splices.len(),
        1,
        "only the unfinished call of the latest turn"
    );
    let tools = tool_rows(&t);
    let by_id = |id: &str| tools.iter().find(|tool| tool.id == id).unwrap();
    assert_eq!(by_id("old").status, ToolStatus::Pending);
    assert_eq!(by_id("old").started_at, None);
    assert_eq!(by_id("done").status, ToolStatus::Done);
    assert_eq!(by_id("done").finished_at, Some(5200));
    assert_eq!(by_id("eval").status, ToolStatus::Running);
    assert_eq!(
        crate::worklog::elapsed_ms(by_id("eval"), 12_000),
        Some(7000)
    );
}
