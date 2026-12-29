use crate::app::tests::{draw, open_chat};
use gpui_kit::{AppContext as _, TestAppContext};
use serde_json::json;

fn pick_compaction_summary(
    cx: &mut TestAppContext,
    native: bool,
) -> (
    gpui_kit::AnyWindowHandle,
    gpui_kit::Entity<crate::app::ChatView>,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    draw(cx, window);
    cx.simulate_input(window, "Unsent draft");
    chat.update(cx, |chat, cx| {
        let mut entry = json!({"type":"compaction", "id":"compact", "summary":"Original summary", "tokensBefore":1000});
        if native {
            entry["providerNative"] = json!({"format":"openai.responses.input", "value":[]});
        }
        chat.apply_rpc(json!({"type":"response","command":"get_tree","success":true,
            "data":{"tree":json!([{"entry":entry,"children":[]}]).to_string(),"leafId":"compact","branchSummarySkipPrompt":false}}),cx);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "enter");
    draw(cx, window);
    (window, chat)
}

#[gpui_kit::test]
fn compaction_summary_pick_and_enter_update_exact_entry_and_reload(cx: &mut TestAppContext) {
    let (window, chat) = pick_compaction_summary(cx, false);
    chat.update(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Original summary");
        assert!(chat.hosts.take_outbox(0).is_empty());
    });
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| {
            chat.input.update(cx, |input, cx| {
                input.set_value("/literal summary\n  second line", window, cx)
            });
        })
    })
    .unwrap();
    cx.simulate_keystrokes(window, "enter");
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        assert_eq!(frames.len(), 1, "{frames:?}");
        let frame = &frames[0];
        assert_eq!(frame["type"], "session_rpc");
        assert_eq!(frame["sessionId"], "s1");
        assert_eq!(frame["runtimeInstanceId"], "r1");
        assert_eq!(frame["command"], json!({"type":"update_compaction_summary", "id":"summary-save:2", "entryId":"compact", "summary":"/literal summary\n  second line"}));
        chat.apply_rpc(json!({"type":"response","id":frame["command"]["id"],"command":"update_compaction_summary","success":true}),cx);
        let frames = chat.hosts.take_outbox(0);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["command"]["type"], "get_messages");
        chat.apply_rpc(json!({"type":"response","id":frames[0]["command"]["id"],"command":"get_messages","success":true,"data":{"messages":[{"role":"compactionSummary","summary":"/literal summary\n  second line","tokensBefore":1000}]}}),cx);
        assert!(chat.session.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:false } if text == "Compaction summary updated")));
        assert!(format!("{:?}", chat.session.main.rows()).contains("/literal summary"));
    });
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Unsent draft")
    });
}

#[gpui_kit::test]
fn compaction_summary_escape_restores_draft_without_sending(cx: &mut TestAppContext) {
    let (window, chat) = pick_compaction_summary(cx, false);
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Unsent draft");
        assert!(chat.hosts.take_outbox(0).is_empty());
        assert!(chat.session.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:false } if text == "Compaction summary edit cancelled")));
    });
}

#[gpui_kit::test]
fn compaction_summary_switch_discards_edit_before_next_submission(cx: &mut TestAppContext) {
    let (window, chat) = pick_compaction_summary(cx, false);
    chat.update(cx, |chat, cx| {
        chat.hosts.list[0].sessions.push(crate::server::SessionSummary::from_value(&json!({"sessionId":"s2","cwd":"/p","status":"running","owner":"server","runtimeInstanceId":"r2"})).unwrap());
        chat.open_session(0, "s2", cx);
    });
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        chat.update(cx, |chat, cx| chat.submit(window, cx))
    })
    .unwrap();
    chat.update(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "");
        assert!(
            chat.hosts
                .take_outbox(0)
                .iter()
                .all(|frame| frame["type"] != "session_rpc")
        );
        chat.open_session(0, "s1", cx);
    });
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Unsent draft")
    });
}

#[gpui_kit::test]
fn compaction_summary_materializes_and_escape_aborts_late_response(cx: &mut TestAppContext) {
    let (window, chat) = pick_compaction_summary(cx, true);
    let id = chat.update(cx, |chat, _| {
        let frames = chat.hosts.take_outbox(0);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["command"], json!({"type":"materialize_compaction_summary","entryId":"compact","id":"summary-load:1"}));
        frames[0]["command"]["id"].clone()
    });
    cx.simulate_keystrokes(window, "escape");
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["command"]["type"], "abort_compaction_summary_materialization");
        chat.apply_rpc(json!({"type":"response","id":id,"command":"materialize_compaction_summary","success":true,"data":{"summary":"Late text"}}),cx);
    });
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Unsent draft")
    });
}

#[gpui_kit::test]
fn compaction_summary_materialized_text_enters_composer(cx: &mut TestAppContext) {
    let (window, chat) = pick_compaction_summary(cx, true);
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        chat.apply_rpc(json!({"type":"response","id":frames[0]["command"]["id"],"command":"materialize_compaction_summary","success":true,"data":{"summary":"Materialized text"}}),cx);
    });
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Materialized text")
    });
}

#[gpui_kit::test]
fn the_goal_pencil_cannot_replace_a_compaction_summary(cx: &mut TestAppContext) {
    let (window, chat) = pick_compaction_summary(cx, false);
    let click_pencil = |cx: &mut TestAppContext| {
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        let pencil = visual.debug_bounds("workflow-edit-goal").unwrap().center();
        visual.simulate_click(pencil, Default::default());
        draw(cx, window);
        chat.read_with(cx, |chat, cx| chat.input.read(cx).value().to_string())
    };
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(
            json!({"type":"extension_ui_request", "id":"s", "method":"setStatus",
            "statusKey":"goal", "statusText":"goal: ship it"}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    assert_eq!(click_pencil(cx), "Original summary");
    chat.update(cx, |chat, cx| {
        chat.cancel_summary_edit(false, cx);
    });
    draw(cx, window);
    assert_eq!(click_pencil(cx), "/goal set ship it");
}

/// The link ends before the reply to a save: the editor was locked for good.
#[gpui_kit::test]
fn a_summary_whose_save_lost_the_link_can_be_saved_again(cx: &mut TestAppContext) {
    let (window, chat) = pick_compaction_summary(cx, false);
    cx.simulate_input(window, " edited");
    cx.simulate_keystrokes(window, "enter");
    chat.update(cx, |chat, cx| {
        assert_eq!(chat.hosts.take_outbox(0).len(), 1);
        chat.links.push(crate::app::hosts::Link::default());
        chat.connection_lost(0, "link lost".into(), cx);
        let errors = &chat.session_action_errors;
        assert!(
            errors.iter().any(|e| e.contains("may not be saved")),
            "{errors:?}"
        );
        assert!(chat.summary.edit.as_ref().unwrap().is_editable());
        assert_eq!(chat.input.read(cx).value(), "Original summary edited");
    });
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Unsent draft");
    });
}
