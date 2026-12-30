use super::*;

#[test]
fn a_running_command_opens_its_output_tail_only_after_two_seconds() {
    use crate::app::rows::shows_running_tail;
    use crate::transcript::{ToolRow, ToolStatus};
    let tool = |name: &str, status, started_at| ToolRow {
        name: name.into(),
        status,
        started_at,
        ..Default::default()
    };
    let now = 10_000;
    // A quick command ends before its tail opens, so the transcript does not jump.
    assert!(!shows_running_tail(
        &tool("bash", ToolStatus::Running, Some(now - 1_999)),
        now
    ));
    assert!(shows_running_tail(
        &tool("bash", ToolStatus::Running, Some(now - 2_000)),
        now
    ));
    // Attached mid-run: the start is unknown, so the tail shows at once.
    assert!(shows_running_tail(
        &tool("bash", ToolStatus::Running, None),
        now
    ));
    assert!(!shows_running_tail(
        &tool("bash", ToolStatus::Done, Some(0)),
        now
    ));
    assert!(!shows_running_tail(
        &tool("read", ToolStatus::Running, Some(0)),
        now
    ));
}

#[test]
fn timer_refreshes_only_rows_with_changing_times() {
    use crate::transcript::{Row, Splice, ThinkingTime, ToolRow, ToolStatus};
    let tool = |status| {
        Row::Tool(std::sync::Arc::new(ToolRow {
            status,
            ..Default::default()
        }))
    };
    let review = |review_at| Row::Supervisor {
        key: "review".into(),
        message: "Waiting".into(),
        review_at,
    };
    let rows = [
        tool(ToolStatus::Done),
        review(Some(60)),
        Row::Text("Ready".into()),
        tool(ToolStatus::Running),
        review(None),
        Row::Thinking(
            "Past".into(),
            ThinkingTime::Finished { elapsed_ms: 830 },
            None,
        ),
        Row::Thinking(
            "Now".into(),
            ThinkingTime::Running { started_ms: 1000 },
            None,
        ),
        Row::Thinking("History".into(), ThinkingTime::Unknown, None),
    ];
    let review_and_work_rows = [
        Splice {
            range: 1..2,
            count: 1,
        },
        Splice {
            range: 3..4,
            count: 1,
        },
        Splice {
            range: 6..7,
            count: 1,
        },
    ];
    assert_eq!(
        super::super::timer_row_updates(&rows, 59),
        review_and_work_rows
    );
    assert_eq!(
        super::super::timer_row_updates(&rows, 60),
        review_and_work_rows[1..]
    );
}

#[gpui_kit::test]
fn the_render_timer_runs_only_while_work_is_shown(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc, time::Duration};

    let (window, chat) = open_chat(cx);
    let ticking = |cx: &TestAppContext| chat.read_with(cx, |chat, _| chat.render_tick.is_some());
    draw(cx, window);
    assert!(!ticking(cx), "an idle transcript must not schedule a tick");

    chat.update(cx, |chat, cx| {
        chat.apply_rpc(json!({"type":"agent_start"}), cx);
        cx.notify();
    });
    draw(cx, window);
    draw(cx, window);
    assert!(ticking(cx));
    let redraws = Rc::new(Cell::new(0));
    let observed = redraws.clone();
    let _observer = cx.update(|cx| cx.observe(&chat, move |_, _| observed.set(observed.get() + 1)));
    cx.run_until_parked();
    cx.background_executor.advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(redraws.get(), 1, "two renders must request only one tick");

    chat.update(cx, |chat, cx| chat.toggle_settings(cx));
    draw(cx, window);
    assert!(!ticking(cx), "Settings hides the still-running transcript");
    chat.update(cx, |chat, cx| chat.toggle_settings(cx));
    draw(cx, window);
    assert!(
        ticking(cx),
        "returning to the transcript restarts the clock"
    );

    chat.update(cx, |chat, cx| {
        chat.apply_rpc(json!({"type":"agent_settled"}), cx);
        cx.notify();
    });
    draw(cx, window);
    assert!(!ticking(cx), "the settled working line does not change");
    let before = redraws.get();
    cx.background_executor.advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(redraws.get(), before);
}

#[gpui_kit::test]
fn live_countdowns_schedule_ticks_but_expired_countdowns_do_not(cx: &mut TestAppContext) {
    use std::time::{Duration, Instant};

    let (window, chat) = open_chat(cx);
    let ticking = |cx: &TestAppContext| chat.read_with(cx, |chat, _| chat.render_tick.is_some());
    let now_ms = super::super::sidebar::unix_now_ms();
    let review = |cx: &mut TestAppContext, id, review_at| {
        chat.update(cx, |chat, cx| {
            let entry = json!({
                "type": "custom",
                "customType": "supervisor-status",
                "id": id,
                "timestamp": now_ms,
                "data": {"displayId": "review", "message": "Waiting", "reviewAt": review_at}
            });
            chat.apply_rpc(json!({"type": "entry_appended", "entry": entry}), cx);
            cx.notify();
        });
        draw(cx, window);
    };
    review(cx, "future", now_ms + 60_000);
    assert!(ticking(cx));
    review(cx, "past", now_ms - 1_000);
    assert!(
        !ticking(cx),
        "a live row can keep an expired review deadline"
    );

    chat.update(cx, |chat, cx| {
        chat.hosts.disconnected(0, "connection lost".into());
        chat.links[0].retry_at = Some(Instant::now() + Duration::from_secs(60));
        cx.notify();
    });
    draw(cx, window);
    assert!(ticking(cx));
    chat.update(cx, |chat, cx| {
        chat.links[0].retry_at = Some(Instant::now());
        cx.notify();
    });
    draw(cx, window);
    assert!(!ticking(cx), "the reconnecting label no longer counts down");
}

fn build_step_message(index: usize) -> Value {
    let content = json!([
        {"type":"text", "text":format!("step {index}")},
        {"type":"toolCall", "id":format!("bash-{index}"), "name":"bash", "arguments":{"command":"true"}}
    ]);
    json!({"type":"message_end", "message":{"role":"assistant", "content":content}})
}

/// A work-entry click drawn before the shown transcript shrank (here
/// another agent's, empty) names rows that are gone: it changes nothing.
#[gpui_kit::test]
fn a_row_click_drawn_for_rows_that_are_gone_is_ignored(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for i in 0..4 {
            chat.apply_rpc(build_step_message(i), cx);
        }
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let last = chat.read_with(&visual, |chat, _| chat.shown().rows().len() - 1);
    let at = visual
        .debug_bounds(Box::leak(format!("work-entry-{last}").into_boxed_str()))
        .expect("last tool row shown")
        .center();
    click_before_repaint(cx, window, &chat, at, |chat, cx| {
        chat.open_agent_transcript(Some("child-x".into()), cx)
    });
    chat.read_with(cx, |chat, _| {
        assert!(chat.shown().rows().is_empty());
        assert!(!chat.row_display.expanded.contains("bash-3"));
    });
}

fn build_read_call(remote_path: &std::path::Path) -> Value {
    let call =
        json!({"type":"toolCall", "id":"read-1", "name":"read", "arguments":{"path":remote_path}});
    json!({"type":"message_end", "message":{"role":"assistant", "content":[call]}})
}

// 360 × 720 portrait screenshot.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAWgAAALQAQAAAACV79f9AAAAN0lEQVR42u3BMQEAAADCoPVPbQo/oAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAvgaBYAABXrcrmgAAAABJRU5ErkJggg==";

#[gpui_kit::test]
fn portrait_prompt_clears_the_following_text(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx,|chat,cx|{
        chat.apply_rpc(json!({"type":"message_end","message":{"role":"user","content":[{"type":"image","mimeType":"image/png","data":PNG}]}}),cx);
        chat.apply_rpc(json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Below the portrait"}]}}),cx);
        cx.notify();
    });
    draw(cx, window);
    cx.run_until_parked();
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let image = visual.debug_bounds("user-image-0").unwrap();
    let text = visual.debug_bounds("message-text-1").unwrap();
    assert!(
        image.size.height > gpui_kit::px(0.) && image.size.height <= gpui_kit::px(280.),
        "{image:?}"
    );
    assert!(image.bottom() <= text.top(), "{image:?} {text:?}");
}

#[gpui_kit::test]
fn a_read_result_image_is_visible_only_while_the_tool_is_expanded(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let remote_path = directory.path().join("remote.png");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        assert!(!chat.hosts.list[0].local);
        assert!(!remote_path.exists());
        chat.apply_rpc(build_read_call(&remote_path), cx);
        chat.apply_rpc(
            json!({"type": "tool_execution_end", "toolCallId": "read-1", "toolName": "read",
            "isError": false, "result": {"content": [
                {"type": "text", "text": "Read image file [image/png]"},
                {"type": "image", "mimeType": "image/png", "data": PNG}
            ]}}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("read-result-image-0").is_none());

    visual.simulate_keystrokes("ctrl-o");
    visual.run_until_parked();
    draw(&mut visual, window);
    let image = visual
        .debug_bounds("read-result-image-0")
        .expect("expanded Read card shows the returned image");
    assert!(image.size.width > gpui_kit::px(0.));
    assert!(
        image.size.height > gpui_kit::px(0.) && image.size.height <= gpui_kit::px(360.),
        "{image:?}"
    );

    visual.simulate_keystrokes("ctrl-o");
    visual.run_until_parked();
    draw(&mut visual, window);
    assert!(visual.debug_bounds("read-result-image-0").is_none());
}

#[gpui_kit::test]
fn collapsed_mailbox_sender_uses_session_and_completed_child_names(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.hosts.list[0].sessions[0].name = Some("Pi Desktop".into());
        chat.agents.load(&[json!({"id":"agent_522", "displayName":"Documentation", "agentType":"documentation-update", "lifecycle":"completed"})]);
        assert_eq!(chat.mailbox_sender("From main / s1:").as_deref(), Some("From Pi Desktop:"));
        assert_eq!(chat.mailbox_sender("From main @ agent-server / s1:").as_deref(), Some("From Pi Desktop @ agent-server:"));
        assert_eq!(chat.mailbox_sender("From agent_522 / child-id:").as_deref(), Some("From Documentation:"));
        assert_eq!(chat.mailbox_sender("From main @ other / s1:"), None);
    });
}

#[gpui_kit::test]
fn late_status_keeps_the_clicked_mailbox_message_expanded(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let message = |name: &str, timestamp: i64| {
        json!({"role": "user", "inputSource": "extension",
            "content": format!("From:\n- agent: main\n\nMessage:\n{name}"), "timestamp": timestamp})
    };
    chat.update(cx, |chat, cx| {
        let splices = chat.session.main.load_attach_history(&json!({"messages": [
            message("First", 1000), message("Second", 3000), message("Third", 4000)
        ]}));
        chat.show_loaded_history(splices, cx);
        cx.notify();
    });
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let second = cx.debug_bounds("incoming-1").unwrap();
    cx.simulate_click(second.center(), Default::default());
    cx.run_until_parked();
    draw(&mut cx, window);
    assert!(cx.debug_bounds("incoming-collapse-1").is_some());
    chat.update(&mut cx, |chat, cx| {
        let entry = json!({"type":"custom", "customType":"supervisor-status", "id":"s", "timestamp":2000,
            "data":{"message":"Checking"}});
        let reply = json!({"type":"response", "command":"get_entries", "success":true,
            "id": format!("{}{}:supervisor-status", super::hosts::ATTACH_STATUS_PREFIX, chat.session.attach_status_request),
            "data":{"entries":[entry]}});
        chat.apply_rpc(reply, cx);
        chat.apply_rpc(json!({"type":"response", "command":"get_entries", "success":true,
            "id": format!("{}{}:server_restart", super::hosts::ATTACH_STATUS_PREFIX, chat.session.attach_status_request),
            "data":{"entries":[]}}), cx);
        cx.notify();
    });
    draw(&mut cx, window);
    assert!(
        cx.debug_bounds("incoming-collapse-2").is_some(),
        "Second moved to row 2 but must stay expanded"
    );
    assert!(
        cx.debug_bounds("incoming-3").is_some(),
        "Third must stay collapsed"
    );
}

/// 2026-12-01: a long answer relayed from another session showed whole.
/// It now arrives collapsed to its sender and first line.
#[gpui_kit::test]
fn a_message_from_another_agent_arrives_collapsed_and_a_click_expands_it(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let envelope =
        "From:\n- agent: main\n\nMessage:\nUser answered questions:\n\n- Cloudflare can do it.";
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "message_end", "message": {"role": "user",
                    "inputSource": "extension", "content": [{"type": "text", "text": envelope}]}}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let collapsed = cx.debug_bounds("incoming-0").expect("collapsed row");
    assert!(cx.debug_bounds("incoming-collapse-0").is_none());
    cx.simulate_click(collapsed.center(), Default::default());
    cx.run_until_parked();
    draw(&mut cx, window);
    let chevron = cx
        .debug_bounds("incoming-collapse-0")
        .expect("expanded row");
    assert!(cx.debug_bounds("incoming-0").is_none());
    cx.simulate_click(chevron.center(), Default::default());
    cx.run_until_parked();
    draw(&mut cx, window);
    assert!(cx.debug_bounds("incoming-0").is_some(), "collapsed again");
}

#[gpui_kit::test]
fn background_compaction_start_stays_in_chat_after_footer_clears(cx: &mut TestAppContext) {
    let (_window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let start = json!({"type":"extension_ui_request", "id":"s1", "method":"setStatus",
                "statusKey":"background-compaction", "statusText":"compacting context"});
        let clear = json!({"type":"extension_ui_request", "id":"s2", "method":"setStatus",
                "statusKey":"background-compaction"});
        chat.apply_rpc(
            json!({"type":"response", "command":"get_state", "success":true,
                "data":{"extensionStatuses":{"background-compaction":"compacting context"}}}),
            cx,
        );
        chat.apply_rpc(clear.clone(), cx);
        assert!(
            chat.session.main.rows().is_empty(),
            "attach did not witness a start"
        );
        chat.apply_rpc(start.clone(), cx);
        chat.apply_rpc(start, cx);
        assert_eq!(
            chat.session.footer.status_line().as_deref(),
            Some("compacting context")
        );
        chat.apply_rpc(clear, cx);
        assert_eq!(chat.session.footer.status_line(), None);
        let [crate::transcript::Row::Notice { text, error: false }] = chat.shown().rows() else {
            panic!(
                "expected a single start notice, got {:?}",
                chat.shown().rows()
            );
        };
        let time = text
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix("] Background compaction started"))
            .unwrap();
        chrono::NaiveTime::parse_from_str(time, "%H:%M:%S").unwrap();
    });
}

/// Like the TUI, an extension `notify` is a transcript line that scrolls
/// away with the chat, not a card pinned above the prompt box.
#[gpui_kit::test]
fn an_extension_notification_is_a_transcript_line(cx: &mut TestAppContext) {
    let (_window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type": "extension_ui_request", "id": "n1", "method": "notify",
                    "message": "The Supervisor asked the user to answer: owner access",
                    "notifyType": "info"}),
            cx,
        );
        assert_eq!(
            chat.session.main.rows().last(),
            Some(&crate::transcript::Row::Notice {
                text: "The Supervisor asked the user to answer: owner access".into(),
                error: false
            })
        );
    });
}

#[gpui_kit::test]
fn a_finished_thinking_row_shows_its_elapsed_time_and_speed(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let message = json!({"role": "assistant", "content": [
        {"type": "thinking", "thinking": "**Preparing parallel verifier calls**", "tokensPerSecond": 38}
    ]});
    let update = |kind: &str| {
        json!({"type": "message_update", "message": message,
            "assistantMessageEvent": {"type": kind, "contentIndex": 0}})
    };
    chat.update(cx, |chat, cx| {
        let mut start = update("thinking_start");
        start["message"]["content"][0] = json!({"type":"thinking", "thinking":""});
        for (event, now_ms) in [
            (start, 1_000),
            (update("thinking_end"), 13_500),
            (json!({"type": "message_end", "message": message}), 14_000),
            (json!({"type": "agent_settled"}), 14_000),
        ] {
            let splices = chat.session.main.apply_at(&event, now_ms);
            chat.sync_rows(splices, cx);
        }
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(
        visual.debug_bounds("work-entry-0").is_some(),
        "thinking row is visible"
    );
    assert!(
        visual.debug_bounds("work-meta-0-12.5s").is_some(),
        "thinking row meta shows 12.5s elapsed"
    );
    assert!(visual.debug_bounds("work-meta-0-38 tok/s").is_some());
}

#[gpui_kit::test]
fn restored_thinking_headers_keep_separate_block_rates_when_expanded(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let history = json!({"messages":[{"role":"assistant", "usage":{"output":900}, "content":[
            {"type":"thinking", "thinking":"**Checking snapshot revision**", "tokensPerSecond":42, "tokensPerSecondEstimated":true},
            {"type":"thinking", "thinking":"Check status", "tokensPerSecond":19},
            {"type":"thinking", "thinking":"No measurement"}
        ]}]});
        let splices = chat.session.main.load_attach_history(&history);
        chat.show_loaded_history(splices, cx);
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let row = visual.debug_bounds("work-entry-0").unwrap();
    assert!(visual.debug_bounds("work-meta-0-≈42 tok/s").is_some());
    visual.simulate_click(row.center(), Default::default());
    visual.run_until_parked();
    draw(&mut visual, window);
    chat.read_with(&visual, |chat, _| {
        assert!(chat.row_display.expanded.contains("thinking:0"))
    });
    assert!(visual.debug_bounds("work-meta-0-≈42 tok/s").is_some());
    assert!(visual.debug_bounds("work-meta-1-19 tok/s").is_some());
    assert!(visual.debug_bounds("work-meta-2-19 tok/s").is_none());
}
