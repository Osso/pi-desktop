use super::*;

#[test]
fn a_late_question_resync_keeps_newer_inbox_updates() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"resync_required", "scope":"questions"}),
        ),
    );
    let request = sent(&mut hosts).remove(0);
    let item = question("q1", "s1", "none", "2026-11-26T10:00:00Z");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":8, "question":item}),
        ),
    );
    hosts.receive(
        0,
        ok(
            &request["id"],
            "list_questions",
            json!({"revision":6, "questions":[]}),
        ),
    );
    assert_eq!(hosts.inbox().len(), 1);
    assert_eq!(hosts.inbox()[0].question_id, "q1");

    // A snapshot at the current revision can still fill a gap.
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"resync_required", "scope":"questions"}),
        ),
    );
    let refresh = sent(&mut hosts).remove(0);
    let other = question("q2", "s1", "none", "2026-11-26T10:00:01Z");
    hosts.receive(
        0,
        ok(
            &refresh["id"],
            "list_questions",
            json!({"revision":8, "questions":[item, other]}),
        ),
    );
    assert_eq!(hosts.inbox().len(), 2);
}

#[test]
fn an_incomplete_question_does_not_hide_a_valid_question_at_the_same_revision() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":4, "question":{"questionId":"q1"}}),
        ),
    );
    let blank = question("  ", "s1", "none", "2026-11-26T10:00:00Z");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":4, "question":blank}),
        ),
    );
    let request = question("q1", "s1", "none", "2026-11-26T10:00:00Z");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":4, "question":request}),
        ),
    );
    let inbox = hosts.inbox();
    assert_eq!(
        inbox
            .iter()
            .map(|row| row.question_id.as_str())
            .collect::<Vec<_>>(),
        ["q1"]
    );
}

#[test]
fn the_inbox_merges_machines_by_host_and_question_id_and_shows_only_questions_for_the_user() {
    let mut hosts = hub(
        json!({}),
        vec![on(
            "aso",
            json!({"sessionId": "s1", "name": "Sidebar work", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
        )],
        vec![
            on("aso", question("q1", "s1", "none", "2026-11-26T10:05:00Z")),
            on(
                "aso",
                question("q2", "s1", "parent", "2026-11-26T10:00:00Z"),
            ),
            on(
                "aso",
                question("q3", "s1", "supervisor", "2026-11-26T10:00:00Z"),
            ),
            // The same question id on another machine is another question.
            question("q1", "s9abcdef0", "escalated", "2026-11-26T10:01:00Z"),
        ],
    );
    assert_eq!(hosts.inbox_count(), 2);
    let rows: Vec<_> = hosts
        .inbox()
        .into_iter()
        .map(|i| (i.host_id, i.question_id, i.session, i.state))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "agent-server".into(),
                "q1".into(),
                "Session s9abcdef".into(),
                InboxState::Escalated
            ),
            (
                "aso".into(),
                "q1".into(),
                "Sidebar work".into(),
                InboxState::Waiting
            ),
        ]
    );
    // A parent-reviewed question escalated later joins the inbox; an
    // answered one leaves it.
    let escalated = question("q2", "s1", "escalated", "2026-11-26T10:00:00Z");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type": "question_updated", "revision": 4, "question": escalated}),
        ),
    );
    assert_eq!(hosts.inbox_count(), 3);
    let mut answered = question("q1", "s9abcdef0", "escalated", "2026-11-26T10:01:00Z");
    answered["state"] = json!("answered");
    hosts.receive(
        0,
        json!({"type": "question_updated", "revision": 5, "question": answered}),
    );
    assert_eq!(hosts.inbox_count(), 2);
    let ids: Vec<_> = hosts
        .inbox()
        .into_iter()
        .map(|i| (i.host_id, i.question_id))
        .collect();
    assert_eq!(
        ids,
        [("aso".into(), "q2".into()), ("aso".into(), "q1".into())]
    );
}

#[test]
fn listed_questions_decode_the_same_choices_as_live_dialogs_with_their_own_id() {
    let questions = json!([{"question":"Targets?", "header":"Build", "multiSelect":true,
            "options":[{"label":"Linux", "description":"x86"}, {"label":"Mac"}]}, {"question":"Notes?"}]);
    let listed = QuestionSummary::from_value(
        &json!({"questionId":"s1:dialog", "questions":questions, "toolCallId":"tool-7"}),
    )
    .unwrap()
    .request;
    let live = QuestionsRequest::from_event(
        &json!({"id":"dialog", "questions":questions, "toolCallId":"tool-7"}),
    )
    .unwrap();
    assert_eq!(listed.id, "s1:dialog");
    assert_eq!(live.id, "dialog");
    assert_eq!(listed.questions, live.questions);
    assert_eq!(listed.tool_call_id.as_deref(), Some("tool-7"));
}

#[test]
fn inbox_and_session_questions_keep_creation_order_within_one_second() {
    let mut later = question("a-later", "s1", "none", "");
    later["createdAt"] = json!(1002);
    let earlier = question("z-earlier", "s1", "none", "1970-01-01T00:00:01.001Z");
    let hosts = hub(
        json!({}),
        vec![],
        vec![on("aso", later), on("aso", earlier)],
    );
    let items = hosts.inbox();
    assert_eq!(
        items
            .iter()
            .map(|item| item.question_id.as_str())
            .collect::<Vec<_>>(),
        ["z-earlier", "a-later"]
    );
    assert_eq!(
        hosts
            .session_question(items[0].host, "s1", &HashMap::new())
            .unwrap()
            .1
            .id(),
        "z-earlier"
    );
}

#[test]
fn a_spoke_approval_belongs_only_to_its_root_in_the_same_account() {
    let mut approval = question("worker:q", "worker", "none", "2026-12-15T10:00:00Z");
    approval["toolCallId"] = json!("approval-7");
    approval["rootRef"] = json!("agent-server/root");
    let mut hosts = hub(json!({}), vec![], vec![on("aso", approval)]);
    let root = ix(&hosts, "agent-server");
    let spoke = ix(&hosts, "aso");
    let other = hosts.add_account("other@agent-server");
    link_account(
        &mut hosts,
        other,
        "agent-server",
        json!([{"hostId":"agent-server","status":"online"}]),
        json!([on("agent-server", session("root", "/other", None))]),
    );
    let other_root = hosts
        .list
        .iter()
        .position(|h| h.account == other && h.host_id == "agent-server")
        .unwrap();
    let find = |host, id| {
        hosts
            .session_question_of_call(host, id, "approval-7")
            .map(|(store, q)| (store, q.id()))
    };
    assert_eq!(find(root, "root"), Some((spoke, "worker:q")));
    assert_eq!(find(root, "other"), None);
    assert_eq!(find(other_root, "root"), None);
    assert_eq!(find(spoke, "worker"), None);
    let dismissed = HashMap::from([(spoke, HashSet::from(["worker:q".into()]))]);
    assert!(hosts.session_question(root, "root", &dismissed).is_none());
}

#[test]
fn a_session_shows_its_own_pending_question_asked_before_the_client_attached() {
    // With a Supervisor configured, pi lists the session's dialog with
    // review "supervisor" until the Supervisor escalates it: the
    // session's own client still shows it (it showed nothing before).
    let call = |mut q: Value, tool_call_id: &str| {
        q["toolCallId"] = json!(tool_call_id);
        q
    };
    let mut child = question("q-child", "s1", "parent", "2026-11-26T09:00:00Z");
    child["agentId"] = json!("agent_1");
    let hosts = hub(
        json!({}),
        vec![on(
            "aso",
            json!({"sessionId": "s1", "name": "Android", "cwd": "/p", "owner": "server", "runtimeInstanceId": "r1"}),
        )],
        vec![
            on(
                "aso",
                call(
                    question("s1:late", "s1", "escalated", "2026-11-26T10:05:00Z"),
                    "call-late",
                ),
            ),
            on(
                "aso",
                call(
                    question("s1:first", "s1", "supervisor", "2026-11-26T10:00:00Z"),
                    "call-first",
                ),
            ),
            on("aso", child),
            on(
                "aso",
                question("q-other", "s2", "none", "2026-11-26T09:00:00Z"),
            ),
        ],
    );
    let aso = hosts.list.iter().position(|h| h.host_id == "aso").unwrap();
    assert_eq!(
        hosts
            .session_question(aso, "s1", &HashMap::new())
            .map(|(_, q)| q.id()),
        Some("s1:first")
    );
    assert_eq!(
        hosts
            .session_question(aso, "s3", &HashMap::new())
            .map(|(_, q)| q.id()),
        None
    );
    // The transcript's "Asking" row finds its call's question.
    assert_eq!(
        hosts
            .session_question_of_call(aso, "s1", "call-late")
            .map(|(_, q)| q.id()),
        Some("s1:late")
    );
    assert_eq!(
        hosts
            .session_question_of_call(aso, "s1", "call-gone")
            .map(|(_, q)| q.id()),
        None
    );
    // The inbox still leaves out the one the Supervisor reviews.
    assert_eq!(hosts.inbox_question(aso, "s1:first"), None);
    let inbox: Vec<_> = hosts.inbox().into_iter().map(|q| q.question_id).collect();
    assert_eq!(inbox, ["q-other", "s1:late"]);
}

#[test]
fn an_escalated_question_names_its_session_and_machine_from_another_machine() {
    let mut source = session("s1", "/p", Some("r1"));
    source["name"] = json!("Sidebar work");
    source["turn"] = json!({"busy":false,"since":"2026-11-26T10:00:00Z"});
    let hosts = hub(
        json!({"questionStoreHost": "agent-server"}),
        vec![on("aso", source)],
        // Stored on the hub (agent-server), asked by aso's session.
        vec![question("q1", "s1", "escalated", "2026-11-26T10:00:00Z")],
    );
    let item = &hosts.inbox()[0];
    assert_eq!(
        (item.host_id.as_str(), item.session.as_str()),
        ("aso", "Sidebar work")
    );
    assert!(hosts.idle_sessions(None).is_empty());
    // The answer still goes to the machine that stores the question.
    assert_eq!(hosts.list[item.host].host_id, "agent-server");
    assert_eq!(hosts.inbox_question(item.host, "q1").as_ref(), Some(item));
    let other = hosts
        .list
        .iter()
        .position(|host| host.host_id == "aso")
        .unwrap();
    assert_eq!(hosts.inbox_question(other, "q1"), None);
}

#[test]
fn an_unlisted_child_names_its_cross_host_owner_without_moving_the_question() {
    let mut child = question("q1", "01a2951f-child", "none", "2026-12-20T10:00:00Z");
    child["sessionName"] = json!("implement");
    child["rootRef"] = json!("aso/root");
    let root = on(
        "aso",
        json!({"sessionId":"root", "name":"NAS Release Manager"}),
    );
    let hosts = hub(json!({}), vec![root], vec![child]);
    let store = ix(&hosts, "agent-server");
    let item = hosts.inbox_question(store, "q1").unwrap();
    assert_eq!(item.host_id, "agent-server");
    assert_eq!(item.session, "implement (aso · NAS Release Manager)");
    assert_eq!(hosts.inbox(), [item]);
    assert!(
        hosts
            .session_question_of_call(ix(&hosts, "aso"), "root", "t")
            .is_none()
    );
}

#[test]
fn the_inbox_uses_the_question_session_name_until_its_own_inventory_name_is_known() {
    let mut pending = question("q1", "worker", "none", "2026-11-26T10:00:00Z");
    pending["sessionName"] = json!("Listed worker name");
    let mut hosts = hub(json!({}), vec![], vec![on("aso", pending.clone())]);
    let aso = ix(&hosts, "aso");
    let assert_label = |hosts: &Hosts, id: &str, source: &str, label: &str| {
        let row = hosts
            .inbox()
            .into_iter()
            .find(|row| row.host == aso && row.question_id == id)
            .unwrap();
        assert_eq!(
            (row.host_id.as_str(), row.session.as_str()),
            (source, label)
        );
        assert_eq!(hosts.inbox_question(aso, id), Some(row));
    };
    assert_label(&hosts, "q1", "aso", "Listed worker name");

    pending["sessionName"] = json!("Updated worker name");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":4, "question":pending}),
        ),
    );
    assert_label(&hosts, "q1", "aso", "Updated worker name");

    let mut worker = session("worker", "/p", Some("r1"));
    worker["name"] = json!("Current worker name");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"session_updated", "revision":6, "session":worker}),
        ),
    );
    assert_label(&hosts, "q1", "aso", "Current worker name");

    let mut approval = question("q-approval", "worker", "none", "2026-11-26T10:00:01Z");
    approval["toolCallId"] = json!("approval-7");
    approval["rootRef"] = json!("agent-server/root");
    approval["sessionName"] = json!("Updated worker name");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":5, "question":approval}),
        ),
    );
    assert_label(&hosts, "q-approval", "agent-server", "Session root");
}

#[test]
fn escalated_questions_are_unavailable_while_the_question_store_machine_is_offline() {
    let mut hosts = hub(
        json!({"questionStoreHost": "aso"}),
        vec![],
        vec![question("q1", "s1", "escalated", "2026-11-26T10:00:00Z")],
    );
    assert_eq!(
        hosts.accounts[0].question_store_host.as_deref(),
        Some("aso")
    );
    assert_eq!(hosts.inbox()[0].state, InboxState::Escalated);
    hosts.receive(
        0,
        json!({"type": "machine_updated", "machine": {"hostId": "aso", "status": "offline"}}),
    );
    assert!(hosts.question_store_offline());
    assert_eq!(hosts.inbox()[0].state, InboxState::Unavailable);
}

#[test]
fn a_question_list_error_is_kept_for_the_inbox() {
    let mut hosts = Hosts::new("agent-server", "aso");
    hosts.connected(0);
    let hello = sent(&mut hosts).remove(0);
    hosts.receive(
        0,
        ok(
            &hello["id"],
            "hello",
            json!({"version": 1, "hostId": "agent-server"}),
        ),
    );
    let lists = sent(&mut hosts);
    let events = hosts.receive(
        0,
        json!({
            "type": "response", "id": lists[2]["id"], "command": "list_questions",
            "success": false, "error": {"code": "store_offline", "message": "store is offline"}
        }),
    );
    assert_eq!(events, [Event::Changed]);
    assert_eq!(
        hosts.accounts[0].question_error.as_deref(),
        Some("store is offline (store_offline)")
    );
}

#[test]
fn a_question_accepts_a_retry_after_rejection_but_not_while_sending() {
    let pending = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
    let mut hosts = hub(
        json!({}),
        vec![],
        vec![on("aso", pending.clone()), on("agent-server", pending)],
    );
    let aso = ix(&hosts, "aso");
    let hub = ix(&hosts, "agent-server");
    let answer = |value| Map::from_iter([("q7?".to_owned(), json!(value))]);
    hosts.answer(aso, "q7", answer("first")).unwrap();
    let first = sent(&mut hosts).remove(0);
    assert!(hosts.answer(aso, "q7", answer("second")).is_err());
    assert!(
        sent(&mut hosts).is_empty(),
        "a second answer must not leave the client"
    );
    hosts.answer(hub, "q7", answer("independent")).unwrap();
    assert_eq!(
        sent(&mut hosts).len(),
        1,
        "another machine can use the same question ID"
    );
    hosts.receive(
        0,
        json!({"type":"response", "id":first["id"], "command":"answer_question", "success":false,
            "error":{"code":"invalid_answer", "message":"Choose an option"}}),
    );
    // Rejected: the question comes back for another answer.
    let back: Vec<_> = hosts.inbox().iter().map(|item| item.host).collect();
    assert_eq!(back, [aso]);
    hosts.answer(aso, "q7", answer("yes")).unwrap();
    let retry = sent(&mut hosts);
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0]["answers"], json!({"q7?":"yes"}));
    assert_eq!(retry[0]["hostId"], "aso");
}

#[test]
fn an_answer_receipt_does_not_clear_a_matching_question_on_another_machine() {
    let question = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
    let mut hosts = hub(
        json!({}),
        vec![],
        vec![
            on("aso", question.clone()),
            on("agent-server", question.clone()),
        ],
    );
    let first = ix(&hosts, "aso");
    let second = ix(&hosts, "agent-server");
    hosts
        .answer(first, "q7", Map::from_iter([("q7?".into(), json!("yes"))]))
        .unwrap();
    let requests = sent(&mut hosts);
    assert_eq!(requests.len(), 1);
    let mut resolved = question;
    resolved["state"] = json!("answered");
    let events = hosts.receive(
        0,
        ok(
            &requests[0]["id"],
            "answer_question",
            json!({"question":resolved}),
        ),
    );
    assert_eq!(
        events,
        at(
            first,
            vec![
                HostEvent::Changed,
                HostEvent::Answered {
                    question_id: "q7".into(),
                    delivery: "accepted".into()
                }
            ]
        )
    );
    let inbox = hosts.inbox();
    assert_eq!(inbox.len(), 1);
    assert_eq!(
        (
            inbox[0].host,
            inbox[0].question_id.as_str(),
            &inbox[0].state
        ),
        (second, "q7", &InboxState::Waiting)
    );
}

#[test]
fn answers_go_to_the_origin_machine_without_attaching() {
    let mut hosts = hub(
        json!({}),
        vec![],
        vec![on(
            "aso",
            question("q7", "s1", "none", "2026-11-26T10:00:00Z"),
        )],
    );
    let aso = ix(&hosts, "aso");
    let mut answers = Map::new();
    answers.insert("q7?".into(), json!("yes"));
    hosts.answer(aso, "q7", answers).unwrap();
    let command = sent(&mut hosts).remove(0);
    assert_eq!(
        (&command["type"], &command["hostId"], &command["answers"]),
        (
            &json!("answer_question"),
            &json!("aso"),
            &json!({"q7?": "yes"})
        )
    );
    assert!(hosts.list[aso].attachment().is_none());
    // The user report: the answered question lingered and was answered
    // twice. It leaves the inbox, its badge and the session at once.
    assert!(hosts.inbox().is_empty());
    assert_eq!(hosts.inbox_count(), 0);
    assert!(hosts.session_question(aso, "s1", &HashMap::new()).is_none());
    assert!(hosts.answer(aso, "q7", Map::new()).is_err());
    let mut answered = question("q7", "s1", "none", "2026-11-26T10:00:00Z");
    answered["state"] = json!("answered");
    let events = hosts.receive(
        0,
        ok(
            &command["id"],
            "answer_question",
            json!({"question": answered, "delivery": "delivered"}),
        ),
    );
    assert_eq!(
        events[1],
        Event::Host(
            aso,
            HostEvent::Answered {
                question_id: "q7".into(),
                delivery: "delivered".into()
            }
        )
    );
    assert!(hosts.inbox().is_empty());
}

#[test]
fn password_prompts_come_from_the_question_list_and_a_new_list_replaces_them() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let prompt = |session: &str, dialog: &str, at: &str| {
        json!({"sessionId": session, "dialogId": dialog, "title": "Grid passphrase\nsecond line",
            "createdAt": at})
    };
    let refresh = |hosts: &mut Hosts, data: Value| {
        hosts.receive(
            0,
            on(
                "aso",
                json!({"type": "resync_required", "scope": "questions"}),
            ),
        );
        let request = sent(hosts).remove(0);
        hosts.receive(0, ok(&request["id"], "list_questions", data));
    };
    refresh(
        &mut hosts,
        json!({"revision": 4, "questions": [], "secretPrompts": [
            prompt("s1", "later", "2026-12-24T10:01:00Z"),
            prompt("s2", "earlier", "2026-12-24T10:00:00Z"),
            {"sessionId": "s3", "title": "no dialog id"},
        ]}),
    );
    let rows: Vec<_> = hosts
        .secret_prompts()
        .into_iter()
        .map(|item| (item.host_id, item.prompt.dialog_id, item.prompt.title))
        .collect();
    assert_eq!(
        rows,
        [
            ("aso".into(), "earlier".into(), "Grid passphrase".into()),
            ("aso".into(), "later".into(), "Grid passphrase".into()),
        ]
    );
    assert_eq!(hosts.inbox_count(), 0, "not a question to answer");
    // An older server sends no `secretPrompts`.
    refresh(&mut hosts, json!({"revision": 5, "questions": []}));
    assert_eq!(hosts.secret_prompts(), []);
}

#[test]
fn a_prompt_update_of_the_hub_replaces_the_prompts_of_all_its_machines() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let prompt = |host: &str, dialog: &str, at: &str| {
        on(
            host,
            json!({"sessionId": "s1", "dialogId": dialog, "title": "Password", "createdAt": at}),
        )
    };
    let own = prompt("agent-server", "own", "2026-12-24T10:00:00Z");
    let spoke = prompt("aso", "spoke", "2026-12-24T10:01:00Z");
    let update = |hosts: &mut Hosts, revision: u64, prompts: Value| {
        hosts.receive(
            0,
            json!({"type": "secret_prompts_updated", "revision": revision, "secretPrompts": prompts}),
        );
        let open: Vec<_> = hosts
            .secret_prompts()
            .into_iter()
            .map(|item| format!("{} {}", item.host_id, item.prompt.dialog_id))
            .collect();
        open
    };
    let none: [&str; 0] = [];
    assert_eq!(
        update(&mut hosts, 10, json!([own, spoke])),
        ["agent-server own", "aso spoke"]
    );
    assert_eq!(update(&mut hosts, 11, json!([spoke])), ["aso spoke"]);
    assert_eq!(
        update(&mut hosts, 10, json!([own, spoke])),
        ["aso spoke"],
        "a late older update"
    );
    // A question update of the hub's machine uses the same numbers.
    let next = question("q1", "s1", "none", "2026-12-24T10:02:00Z");
    hosts.receive(
        0,
        json!({"type": "question_updated", "revision": 12, "question": next}),
    );
    assert_eq!(update(&mut hosts, 13, json!([])), none);
    assert_eq!(hosts.inbox_count(), 1, "the question stays");
}

/// The report: a row showed a blank line and the cut start of the next paragraph.
#[test]
fn an_inbox_row_shows_the_first_paragraph_of_its_question_on_one_line() {
    let mut hosts = hub(json!({}), vec![], vec![]);
    let mut item = question("q1", "s1", "none", "2026-11-26T10:00:00Z");
    item["questions"][0]["question"] =
        json!("Merge the fix,\nand deploy it?\n\nWhy: it is needed.");
    hosts.receive(
        0,
        on(
            "aso",
            json!({"type":"question_updated", "revision":8, "question":item}),
        ),
    );
    assert_eq!(hosts.inbox()[0].title, "Merge the fix, and deploy it?");
}
