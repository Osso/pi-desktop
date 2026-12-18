use super::*;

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
fn server_restart_notices_follow_history_and_live_entries() {
    let mut t = Transcript::default();
    t.load_attach_history(&json!({"messages":[
        {"role":"user","content":"first","timestamp":1000},
        {"role":"user","content":"second","timestamp":3000}
    ]}));
    let entry = |id, reason, at| json!({"type":"custom","customType":"server_restart","id":id,"timestamp":at,"data":{"reason":reason}});
    let crash = entry("b", "crash", 4000);
    t.apply(&json!({"type":"entry_appended","entry":crash}));
    assert!(matches!(
        t.rows().last(),
        Some(Row::Restart(
            "Pi server restarted this session after a worker crash"
        ))
    ));
    t.apply_attach_statuses(
        &json!({"success":true,"data":{"entries":[entry("a", "server", 2000), crash]}}),
    );
    assert!(
        matches!(
            t.rows(),
            [
                Row::User(..),
                Row::Restart("Pi server restarted this session"),
                Row::User(..),
                Row::Restart("Pi server restarted this session after a worker crash")
            ]
        ),
        "{:?}",
        t.rows()
    );
}
