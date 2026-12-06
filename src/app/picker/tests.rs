use crate::app::tests::{draw, open_chat};
use gpui_kit::{AppContext as _, TestAppContext, VisualTestContext, point, px};
use serde_json::json;

struct BranchHub {
    connection: crate::host::HostConnection,
    incoming: futures::channel::mpsc::UnboundedReceiver<crate::host::Incoming>,
    _state: tempfile::NamedTempFile,
    sent: Vec<serde_json::Value>,
}

impl BranchHub {
    fn start() -> Self {
        let state = tempfile::NamedTempFile::new().unwrap();
        serde_json::to_writer(state.as_file(), &json!({
            "hub":"agent-server", "machines": {
                "agent-server": {"imports":{"/local.jsonl":{"sessionId":"local-import","cwd":"/local/project"}}},
                "aso": {"imports":{"/remote file.jsonl":{"sessionId":"remote-import","cwd":"/remote/project","messages":[{"role":"user","content":"Imported prompt"}]}},
                    "sessions":[{"sessionId":"source","cwd":"/work/app","status":"running","owner":"server","attachment":"rpc","runtimeInstanceId":"rt-source"}],
                    "messages":{"source":[{"role":"user","content":"First prompt"},{"role":"assistant","content":[{"type":"text","text":"First reply"}]},{"role":"user","content":"Edit this prompt"}]}}
            }
        })).unwrap();
        let argv = vec![
            "env".into(),
            format!("FAKE_PI_STATE={}", state.path().display()),
            "python3".into(),
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/fake_pi_server.py"
            )
            .into(),
        ];
        let (connection, incoming) =
            crate::host::HostConnection::spawn("fake-branch-hub", &argv).unwrap();
        Self {
            connection,
            incoming,
            _state: state,
            sent: Vec::new(),
        }
    }

    fn until(
        &mut self,
        chat: &gpui_kit::Entity<super::ChatView>,
        cx: &mut TestAppContext,
        done: impl Fn(&super::ChatView) -> bool,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let (frames, complete) =
                chat.update(cx, |chat, _| (chat.hosts.take_outbox(0), done(chat)));
            for frame in frames {
                self.connection.send(&frame).unwrap();
                self.sent.push(frame);
            }
            if complete {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "fake hub timed out: {:?}",
                self.sent
            );
            match self.incoming.try_recv() {
                Ok(crate::host::Incoming::Event(message)) => chat.update(cx, |chat, cx| {
                    for event in chat.hosts.receive(0, message) {
                        // The test owns the transport, not ChatView's reconnect loop.
                        if !matches!(event, crate::server::Event::HubOnline) {
                            chat.on_hub_event(0, event, cx);
                        }
                    }
                }),
                Err(futures::channel::mpsc::TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                _ => panic!("fake hub connection failed"),
            }
        }
    }
}

#[gpui_kit::test]
fn fork_and_clone_open_new_sessions_through_fake_hub(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let mut hub = BranchHub::start();
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.selected = None;
        chat.hosts = crate::server::Hosts::new("agent-server", "aso");
        chat.hosts.connected(0);
    });
    hub.until(&chat, cx, |chat| {
        chat.hosts
            .list
            .iter()
            .any(|host| host.session("source").is_some())
    });
    let aso = chat.update(cx, |chat, cx| {
        let aso = chat
            .hosts
            .list
            .iter()
            .position(|host| host.host_id == "aso")
            .unwrap();
        chat.open_session(aso, "source", cx);
        aso
    });
    hub.until(&chat, cx, |chat| !chat.loading);
    chat.update(cx, |chat, cx| assert!(chat.run_builtin("/fork", cx)));
    hub.until(&chat, cx, |chat| chat.picker_labels().len() == 2);
    assert_eq!(
        chat.update(cx, |chat, _| chat.picker_labels()),
        ["First prompt", "Edit this prompt"]
    );
    draw(cx, window);
    cx.simulate_keystrokes(window, "down enter");
    hub.until(&chat, cx, |chat| {
        !chat.loading
            && chat
                .selected
                .as_ref()
                .is_some_and(|s| s.session_id != "source")
    });
    draw(cx, window);
    let fork_id = chat.update(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Edit this prompt");
        assert_eq!(chat.selected.as_ref().unwrap().host, aso);
        let id = chat.selected.as_ref().unwrap().session_id.clone();
        chat.open_session(aso, "source", cx);
        id
    });
    hub.until(&chat, cx, |chat| !chat.loading);
    chat.update(cx, |chat, cx| assert!(chat.run_builtin("/clone", cx)));
    hub.until(&chat, cx, |chat| {
        !chat.loading
            && chat
                .selected
                .as_ref()
                .is_some_and(|s| s.session_id != "source")
    });
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        let selected = chat.selected.as_ref().unwrap();
        assert_eq!(selected.host, aso);
        assert_ne!(selected.session_id, fork_id);
        assert_eq!(chat.input.read(cx).value(), "");
    });
    let list = hub
        .sent
        .iter()
        .find(|frame| frame["command"]["type"] == "get_fork_messages")
        .unwrap();
    assert_eq!(list["hostId"], "aso");
    assert_eq!(list["sessionId"], "source");
    for (kind, entry) in [
        ("fork_session", json!("entry-2")),
        ("clone_session", json!(null)),
    ] {
        let frame = hub.sent.iter().find(|frame| frame["type"] == kind).unwrap();
        assert_eq!(frame["hostId"], "aso");
        assert_eq!(frame["sessionId"], "source");
        assert_eq!(frame["entryId"], entry);
    }
}

#[gpui_kit::test]
fn import_opens_worker_on_local_or_selected_machine_through_fake_hub(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    let mut hub = BranchHub::start();
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.selected = None;
        chat.hosts = crate::server::Hosts::new("agent-server", "agent-server");
        chat.hosts.connected(0);
    });
    hub.until(&chat, cx, |chat| {
        chat.hosts
            .list
            .iter()
            .any(|h| h.session("source").is_some())
    });
    chat.update(cx, |chat, cx| {
        assert!(chat.run_builtin("/import /local.jsonl", cx))
    });
    hub.until(&chat, cx, |chat| {
        !chat.loading
            && chat
                .selected
                .as_ref()
                .is_some_and(|s| s.session_id == "local-import")
    });
    chat.update(cx, |chat, cx| {
        let selected = chat.selected.as_ref().unwrap();
        assert_eq!(chat.hosts.list[selected.host].host_id, "agent-server");
        assert_eq!(chat.session_cwd(), "/local/project");
        let aso = chat
            .hosts
            .list
            .iter()
            .position(|h| h.host_id == "aso")
            .unwrap();
        chat.open_session(aso, "source", cx);
    });
    hub.until(&chat, cx, |chat| !chat.loading);
    chat.update(cx, |chat, cx| {
        assert!(chat.run_builtin("/import /remote file.jsonl", cx))
    });
    hub.until(&chat, cx, |chat| {
        !chat.loading
            && chat
                .selected
                .as_ref()
                .is_some_and(|s| s.session_id == "remote-import")
    });
    chat.update(cx, |chat, cx| {
        let selected = chat.selected.as_ref().unwrap();
        assert_eq!(chat.hosts.list[selected.host].host_id, "aso");
        assert_eq!(chat.session_cwd(), "/remote/project");
        assert!(chat.run_builtin("/import /missing.jsonl", cx));
    });
    hub.until(&chat, cx, |chat| chat.main.rows().iter().any(|r| matches!(r, crate::transcript::Row::Notice { text, error: true } if text.contains("Session file not found: /missing.jsonl"))));
    chat.update(cx, |chat, cx| {
        assert_eq!(chat.selected.as_ref().unwrap().session_id, "remote-import");
        assert!(chat.run_builtin("/import", cx));
        assert!(chat.main.rows().iter().any(|r| matches!(r, crate::transcript::Row::Notice { text, error: true } if text == "Usage: /import <path>")));
        assert!(chat.hosts.take_outbox(0).is_empty());
    });
    let imports: Vec<_> = hub
        .sent
        .iter()
        .filter(|f| f["type"] == "import_session")
        .collect();
    assert_eq!(imports.len(), 3);
    for (frame, host, path) in [
        (imports[0], "agent-server", "/local.jsonl"),
        (imports[1], "aso", "/remote file.jsonl"),
        (imports[2], "aso", "/missing.jsonl"),
    ] {
        assert_eq!(frame["hostId"], host);
        assert_eq!(frame["path"], path);
        assert!(frame.get("cwd").is_none());
        assert!(frame.get("sessionId").is_none());
    }
}

fn open_many_model_picker(
    cx: &mut TestAppContext,
) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<super::ChatView>) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| chat.links.clear());
    let models: Vec<_> = (0..16)
        .map(|ix| json!({"provider": "test", "id": format!("choice-{ix}"), "name": ""}))
        .collect();
    chat.update(cx, |chat, cx| {
        chat.open_model_picker(&json!({}), &json!({"models": models}), cx);
    });
    draw(cx, window);
    (window, chat)
}

#[gpui_kit::test]
fn escape_stops_the_turn_after_a_branch_summary_request_is_refused(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    draw(cx, window);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.main.set_running(true);
        chat.navigate_tree(json!({"type":"navigate_tree", "entryId":"branch", "summarize":true}), cx);
        let frame = chat.hosts.take_outbox(0).into_iter().find(|f| f["command"]["type"] == "navigate_tree").unwrap();
        let reply = json!({"type":"response", "id":frame["id"], "command":"session_rpc", "success":false,
            "error":{"code":"read_only", "message":"Session is read-only"}});
        for event in chat.hosts.receive(0, reply) { chat.on_hub_event(0, event, cx); }
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "escape");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let commands: Vec<_> = frames.iter().map(|f| &f["command"]["type"]).collect();
    assert_eq!(commands, [&json!("abort")]);
}

#[gpui_kit::test]
fn an_offline_tree_request_does_not_announce_a_running_summary(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.hosts.disconnected(0, "connection reset".into());
        chat.navigate_tree(
            json!({"type":"navigate_tree", "entryId":"branch", "summarize":true}),
            cx,
        );
        let notices: Vec<_> = chat
            .main
            .rows()
            .iter()
            .filter_map(|row| match row {
                crate::transcript::Row::Notice { text, error } => Some((text, error)),
                _ => None,
            })
            .collect();
        assert_eq!(
            notices.len(),
            1,
            "only the connection error should be shown"
        );
        assert!(*notices[0].1 && notices[0].0.contains("connection reset"));
    });
}

#[gpui_kit::test]
fn standard_tree_summary_choices_navigate_without_custom_instructions(cx: &mut TestAppContext) {
    for (keys, summarize) in [("enter", false), ("down enter", true)] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.choose_tree_target("branch-2", true, cx);
        });
        draw(cx, window);
        cx.simulate_keystrokes(window, keys);
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(frames.len(), 1);
        let command = &frames[0]["command"];
        assert_eq!(command["type"], "navigate_tree");
        assert_eq!(command["entryId"], "branch-2");
        assert_eq!(command["summarize"], summarize);
        assert!(command.get("customInstructions").is_none());
    }
}

#[gpui_kit::test]
fn cancelled_tree_navigation_keeps_the_draft_and_only_an_abort_requests_the_tree(
    cx: &mut TestAppContext,
) {
    for (data, expected_notice, expected_commands) in [
        (
            json!({"aborted":true}),
            "Branch summarization cancelled",
            &["get_tree"][..],
        ),
        (
            json!({"cancelled":true}),
            "Navigation cancelled by an extension",
            &[][..],
        ),
    ] {
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, _| chat.links.clear());
        draw(cx, window);
        cx.simulate_input(window, "Unsent notes");
        let response =
            json!({"type":"response", "command":"navigate_tree", "success":true, "data":data});
        chat.update(cx, |chat, cx| chat.apply_rpc(response, cx));
        draw(cx, window);
        chat.update(cx, |chat, cx| {
            assert_eq!(chat.input.read(cx).value(), "Unsent notes");
            let notice_shown = chat.main.rows().iter().any(|row| {
                matches!(row, crate::transcript::Row::Notice { text, error: false } if text == expected_notice)
            });
            assert!(notice_shown, "missing notice: {expected_notice}");
            let frames = chat.hosts.take_outbox(0);
            let commands: Vec<_> = frames
                .iter()
                .map(|frame| frame["command"]["type"].as_str().unwrap())
                .collect();
            assert_eq!(commands, expected_commands);
        });
    }
}

#[gpui_kit::test]
fn custom_tree_instructions_are_sent_with_the_selected_branch(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.choose_tree_target("branch-2", true, cx);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "down down enter");
    draw(cx, window);
    cx.simulate_input(window, "  explain the café test  ");
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1);
    let command = &frames[0]["command"];
    assert_eq!(command["type"], "navigate_tree");
    assert_eq!(command["entryId"], "branch-2");
    assert_eq!(command["summarize"], true);
    assert_eq!(command["customInstructions"], "explain the café test");
}

#[gpui_kit::test]
fn missing_models_do_not_replace_a_filtered_picker(cx: &mut TestAppContext) {
    let (window, chat) = open_many_model_picker(cx);
    cx.simulate_input(window, "choice-12");
    chat.update(cx, |chat, cx| {
        let reply = |data| json!({"type":"response", "command":"get_available_models", "success":true, "data":data});
        assert_eq!(chat.picker_labels(), ["test/choice-12"]);
        chat.apply_rpc(reply(json!({})), cx);
        assert_eq!(chat.picker_labels(), ["test/choice-12"]);
        assert!(chat.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:true } if text.contains("get_available_models"))));
        chat.apply_rpc(reply(json!({"models":[]})), cx);
        assert!(chat.picker_labels().is_empty());
    });
}

#[gpui_kit::test]
fn typing_extends_a_prefilled_model_query(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.open_model_picker(
            &json!({"id":"models-query:café"}),
            &json!({"models":[
                {"provider":"local","id":"café1"}, {"provider":"local","id":"café2"},
                {"provider":"local","id":"alternate2"}
            ]}),
            cx,
        );
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "2");
    chat.read_with(cx, |chat, _| {
        assert_eq!(chat.picker_labels(), ["local/café2"])
    });
}

#[gpui_kit::test]
fn resume_picker_reopens_an_ended_external_session_with_its_original_id(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let session = crate::server::SessionSummary::from_value(&json!({
            "sessionId": "saved-id", "name": "Saved work", "cwd": "/p",
            "owner": "external", "status": "ended", "attachment": "none"
        }))
        .unwrap();
        chat.hosts.list[0].sessions.push(session);
        chat.request_session_picker("Saved work");
        cx.notify();
    });
    draw(cx, window);
    assert_eq!(
        chat.read_with(cx, |chat, _| chat.picker_labels()),
        ["Saved work"]
    );
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let starts: Vec<_> = frames
        .iter()
        .filter(|f| f["type"] == "start_session")
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["resumeSessionId"], "saved-id");
    assert_eq!(starts[0]["cwd"], "/p");
}

#[gpui_kit::test]
fn resume_all_filters_same_machine_sessions_by_account(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let session = |id: &str| {
            crate::server::SessionSummary::from_value(&json!({
            "sessionId": id, "name": "Build", "cwd": "/p", "owner": "external", "status": "ended"
        })).unwrap()
        };
        chat.hosts.list[0].sessions.push(session("own-build"));
        let mut other = crate::server::Host::new("agent-server".into(), false);
        other.account = chat.hosts.add_account("allison@agent-server");
        other.label = "agent-server (allison)".into();
        other.sessions.push(session("other-build"));
        chat.hosts.list.push(other);
        for command in ["/resume all allison Build", "/resume all\tallison Build"] {
            assert!(chat.run_builtin(command, cx));
            let Some(super::PickerState::Pending(picker)) = &chat.picker else {
                panic!("expected resume picker")
            };
            assert_eq!(picker.filtered().len(), 1, "{command:?}");
            assert_eq!(
                picker.chosen().unwrap().command,
                json!({"type":"open_session","host":1,"sessionId":"other-build"})
            );
        }
        assert!(chat.run_builtin("/resume allison Build", cx));
        assert!(
            chat.picker_labels().is_empty(),
            "allison is a filter word, not the all scope"
        );
    });
}

#[gpui_kit::test]
fn escape_closes_filtered_model_picker_without_interrupting_turn(cx: &mut TestAppContext) {
    use gpui_kit::{AppContext as _, Focusable as _};

    let (window, chat) = open_many_model_picker(cx);
    chat.update(cx, |chat, _| {
        chat.main.set_running(true);
        chat.hosts.take_outbox(0);
    });
    cx.simulate_keystrokes(window, "1");
    draw(cx, window);
    assert_eq!(chat.read_with(cx, |chat, _| chat.picker_labels().len()), 7);
    // The composer remains visible and can take focus while the picker is open.
    cx.update_window(window, |_, window, cx| {
        chat.read(cx)
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        let chat = chat.read(cx);
        assert!(chat.picker.is_none(), "Escape left the picker open");
        assert!(chat.input.read(cx).focus_handle(cx).is_focused(window));
    })
    .unwrap();
    assert!(
        chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
            .is_empty()
    );
}

#[gpui_kit::test]
fn model_cycle_keys_send_direction_or_open_child_picker(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    for (keys, expected) in [
        ("ctrl-p", json!({"type":"cycle_model"})),
        (
            "ctrl-shift-p",
            json!({"type":"cycle_model","direction":"backward"}),
        ),
    ] {
        cx.simulate_keystrokes(window, keys);
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(frames.len(), 1, "{keys}: {frames:?}");
        let mut command = frames[0]["command"].clone();
        assert!(
            command
                .as_object_mut()
                .unwrap()
                .remove("id")
                .unwrap()
                .is_string()
        );
        assert_eq!(command, expected);
    }
    chat.update(cx, |chat, cx| {
        chat.agents.load(&[json!({"id":"agent_7", "displayName":"helper", "agentType":"implement", "lifecycle":"running"})]);
        chat.select_agent(Some("agent_7".into()), cx);
        chat.hosts.take_outbox(0);
    });
    draw(cx, window);
    for keys in ["ctrl-p", "ctrl-shift-p"] {
        cx.simulate_keystrokes(window, keys);
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(frames.len(), 1, "{keys}: {frames:?}");
        assert_eq!(
            frames[0]["command"],
            json!({"type":"get_available_models","id":"agent-models:agent_7"})
        );
    }
}

#[gpui_kit::test]
fn enter_in_a_filtered_model_picker_sends_the_choice_to_its_target(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.agents.load(&[json!({"id":"agent_7", "displayName":"helper", "agentType":"implement", "lifecycle":"running"})]);
        chat.select_agent(Some("agent_7".into()), cx);
        chat.hosts.take_outbox(0);
        chat.request_composer_model_picker("astra", cx);
    });
    let child = pick_filtered_model(cx, window, &chat);
    assert_eq!(child["type"], "call_tool");
    assert_eq!(child["toolName"], "set_agent_model");
    assert_eq!(
        child["params"],
        json!({"agentId":"agent_7", "provider":"proxy", "modelId":"gpt-6-astra"})
    );

    chat.update(cx, |chat, cx| chat.request_model_picker("astra", cx));
    let main = pick_filtered_model(cx, window, &chat);
    assert_eq!(main["type"], "set_model");
    assert_eq!(main["provider"], "proxy");
    assert_eq!(main["modelId"], "gpt-6-astra");
}

fn pick_filtered_model(
    cx: &mut TestAppContext,
    window: gpui_kit::AnyWindowHandle,
    chat: &gpui_kit::Entity<super::ChatView>,
) -> serde_json::Value {
    chat.update(cx, |chat, cx| {
        let frames = chat.hosts.take_outbox(0);
        assert_eq!(frames.len(), 1);
        let request = &frames[0]["command"];
        assert_eq!(request["type"], "get_available_models");
        chat.apply_rpc(json!({"type":"response", "id":request["id"], "command":"get_available_models", "success":true,
            "data":{"models":[{"provider":"proxy", "id":"gpt-6-luna"}, {"provider":"proxy", "id":"gpt-6-astra"}]}}), cx);
        assert_eq!(chat.picker_labels(), ["proxy/gpt-6-astra"]);
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1);
    frames[0]["command"].clone()
}

#[gpui_kit::test]
fn model_pickers_keep_the_current_provider_for_a_shared_model_id(cx: &mut TestAppContext) {
    let (_, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.footer.apply(
            &json!({"type":"response", "command":"get_state", "success":true,
            "data":{"model":{"provider":"second", "id":"shared"}}}),
        );
        chat.agents
            .load(&[json!({"id":"agent_7", "model":{"providerId":"third", "modelId":"shared"}})]);
        let data = json!({"models":[{"provider":"first", "id":"shared"},
            {"provider":"second", "id":"shared"}, {"provider":"third", "id":"shared"}]});
        for (request, expected) in [
            ("main-models", "second/shared"),
            ("agent-models:agent_7", "third/shared"),
        ] {
            chat.open_model_picker(&json!({"id":request}), &data, cx);
            let Some(super::PickerState::Pending(picker)) = &chat.picker else {
                panic!("expected model picker")
            };
            assert_eq!(picker.chosen().unwrap().label, expected);
        }
    });
}

#[gpui_kit::test]
fn wheel_scroll_reveals_and_click_selects_an_initially_hidden_model(cx: &mut TestAppContext) {
    let (window, chat) = open_many_model_picker(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_keystrokes("down");
    let list = visual.debug_bounds("picker-items").expect("picker list");
    visual.simulate_event(gpui_kit::ScrollEvent {
        position: list.center(),
        delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-500.))),
        ..Default::default()
    });
    let choice = visual
        .debug_bounds("picker-row-15")
        .expect("wheel reveals the initially hidden choice");
    visual.simulate_click(choice.center(), Default::default());

    visual.update(|_, cx| {
        assert!(chat.read(cx).picker.is_none(), "click closes the picker");
        chat.update(cx, |chat, _| {
            let sent = chat.hosts.take_outbox(0);
            assert!(
                sent.iter()
                    .any(|message| message["command"]["modelId"] == "choice-15"),
                "click selects the scrolled-to model: {sent:?}"
            );
        });
    });
}

#[gpui_kit::test]
fn filtering_during_a_model_click_does_not_switch_to_the_replacement(cx: &mut TestAppContext) {
    for repaint in [false, true] {
        let (window, chat) = open_many_model_picker(cx);
        let mut visual = VisualTestContext::from_window(window, cx);
        visual.simulate_keystrokes("down");
        let at = visual
            .debug_bounds("picker-row-0")
            .expect("first model visible")
            .center();
        visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
        chat.update(&mut visual, |chat, cx| {
            let Some(super::PickerState::Open(panel)) = &mut chat.picker else {
                panic!("open picker")
            };
            panel.picker.set_query("choice-1");
            if repaint {
                cx.notify();
            }
        });
        if repaint {
            draw(&mut visual, window);
        }
        visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
        chat.update(&mut visual, |chat, _| {
            let sent = chat.hosts.take_outbox(0);
            assert!(
                !sent
                    .iter()
                    .any(|frame| frame["command"]["type"] == "set_model"),
                "{sent:?}"
            );
            assert!(matches!(chat.picker, Some(super::PickerState::Open(_))));
        });
    }
}

#[gpui_kit::test]
fn keyboard_navigation_scrolls_the_selected_model_into_view(cx: &mut TestAppContext) {
    let (window, _) = open_many_model_picker(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_keystrokes(
        "down down down down down down down down down down down down down down down",
    );

    let list = visual.debug_bounds("picker-items").expect("picker list");
    let selected = visual
        .debug_bounds("picker-row-15")
        .expect("keyboard selection reveals row 15");
    assert!(
        selected.top() >= list.top() && selected.bottom() <= list.bottom(),
        "selected row {selected:?} must be inside list bounds {list:?}"
    );
}

fn pick_compaction_summary(
    cx: &mut TestAppContext,
    native: bool,
) -> (gpui_kit::AnyWindowHandle, gpui_kit::Entity<super::ChatView>) {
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
        assert!(chat.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:false } if text == "Compaction summary updated")));
        assert!(format!("{:?}", chat.main.rows()).contains("/literal summary"));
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
        assert!(chat.main.rows().iter().any(|row| matches!(row, crate::transcript::Row::Notice { text, error:false } if text == "Compaction summary edit cancelled")));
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
