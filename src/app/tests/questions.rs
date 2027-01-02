use super::*;

/// The report: Esc on a tool approval prompt stopped the whole turn
/// (the window's own Esc handler runs before the dialog's) and left the
/// prompt open. Esc now answers the dialog with its cancellation.
#[gpui_kit::test]
fn esc_cancels_a_dialog_shown_during_a_turn_instead_of_aborting_it(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.session.main.set_running(true);
        chat.session
            .main
            .apply(&json!({"type": "extension_ui_request", "id": "d1",
                "method": "select", "title": "Approve bash?", "options": ["Allow once", "Deny"]}));
    });
    draw(cx, window);
    assert!(chat.read_with(cx, |chat, _| chat.session.dialog.is_some()));

    cx.simulate_keystrokes(window, "escape");
    chat.read_with(cx, |chat, _| {
        assert!(chat.session.dialog.is_none(), "the panel closed");
        assert!(
            chat.session.main.active_dialog().is_none(),
            "the dialog was answered"
        );
    });
}

fn build_question_request(id: &str, questions: Value) -> Value {
    json!({"type":"extension_ui_request", "method":"questions", "id":id, "questions":questions})
}

#[gpui_kit::test]
fn full_question_scrolls_with_history_and_keeps_the_answer(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, ScrollEvent, point, px, size};
    let (window, chat) = open_chat(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_resize(size(px(940.), px(740.)));
    chat.update(&mut visual, |chat, cx| {
        for i in 0..55 {
            chat.apply_rpc(json!({"type":"message_end", "message":{"role":"user", "content":format!("history {i}")}}), cx);
        }
        let options = ["Check drafts", "I will check"].map(|label| json!({"label":label,"description":"Review the folder before choosing. ".repeat(3)}));
        let question = "The release is live and older messages are available. ".repeat(9);
        chat.apply_rpc(build_question_request("q", json!([{"header":"Drafts", "question":question, "options":options}])), cx);
    });
    draw(&mut visual, window);
    visual.simulate_keystrokes("h i");
    let viewport = visual.debug_bounds("chat-timeline").unwrap();
    let prompt = visual.debug_bounds("question-text-0").unwrap();
    let submit = visual.debug_bounds("question-submit").unwrap();
    assert!(prompt.top() >= viewport.top() && submit.bottom() <= viewport.bottom());
    let replies = visual.debug_bounds("quick-decide-0").unwrap();
    assert!(replies.bottom() <= submit.top() && replies.top() > prompt.bottom());
    let position = prompt.center();
    visual.simulate_mouse_move(position, None, Default::default());
    // The virtual list measures earlier messages as the wheel reveals them.
    for lines in [3., -3.] {
        for _ in 0..18 {
            visual.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., lines)),
                ..Default::default()
            });
            draw(&mut visual, window);
        }
        for id in ["question-text-0", "question-submit", "composer-enter-mode"] {
            let visible = visual
                .debug_bounds(id)
                .is_some_and(|b| viewport.contains(&b.center()));
            assert_eq!(
                visible,
                lines < 0.,
                "{id} after scrolling by {lines} lines per step: {:?}, viewport {viewport:?}",
                visual.debug_bounds(id)
            );
        }
    }
    visual.simulate_keystrokes("x");
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(
            chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
            "hix"
        )
    });
}

#[gpui_kit::test]
fn wheel_and_page_keys_scroll_an_oversized_inbox_question_without_moving_submit(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{Focusable as _, ScrollDelta, ScrollEvent, point, px, size};

    let (window, chat) = open_chat(cx);
    let mut visual = VisualTestContext::from_window(window, cx);
    visual.simulate_resize(size(px(900.), px(760.)));
    let description = "Review these release notes before choosing.\n\n".repeat(20);
    let questions = json!([{"question":"Ready to release?", "options":[
        {"label":"Release", "description":description}
    ]}]);
    chat.update(&mut visual, |chat, cx| {
        let listed = json!({"questionId":"q","sessionId":"other","state":"pending","review":"none","questions":questions});
        chat.hosts.receive(0, build_listed_question_update(10, listed));
        chat.view = crate::app::View::Inbox { open: None };
        cx.notify();
    });
    draw(&mut visual, window);
    visual.simulate_keystrokes("enter");
    draw(&mut visual, window);

    let bounds = |visual: &mut VisualTestContext, selector: &'static str| {
        visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector} bounds"))
    };
    let viewport = bounds(&mut visual, "question-scroll");
    let first_option = bounds(&mut visual, "question-choice-0-0");
    let submit = bounds(&mut visual, "question-submit");
    assert!(viewport.contains(&first_option.center()));
    assert!(bounds(&mut visual, "quick-decide-0").top() >= viewport.bottom());

    let redraw_with_fixed_submit = |visual: &mut VisualTestContext, input: &str| {
        draw(visual, window);
        assert_eq!(bounds(visual, "question-submit"), submit, "after {input}");
    };
    let wheel = |visual: &mut VisualTestContext, position, lines| {
        visual.simulate_mouse_move(position, None, Default::default());
        visual.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., lines)),
            ..Default::default()
        });
    };
    // Use a wheel delta large enough to reach either end in one event.
    let end_to_end_lines = 100.;
    wheel(&mut visual, first_option.center(), -end_to_end_lines);
    redraw_with_fixed_submit(&mut visual, "wheel down over the option");
    let quick_reply = bounds(&mut visual, "quick-decide-0");
    assert!(
        viewport.contains(&quick_reply.center()),
        "wheel down reveals the quick reply"
    );

    wheel(&mut visual, viewport.center(), end_to_end_lines);
    redraw_with_fixed_submit(&mut visual, "wheel up");
    assert_eq!(bounds(&mut visual, "question-choice-0-0"), first_option);

    let assert_other_focused = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].read(cx);
            assert!(other.focus_handle(cx).is_focused(window));
            assert_eq!(other.value(), "");
        });
    };
    assert_other_focused(&mut visual);
    visual.simulate_keystrokes("pagedown");
    redraw_with_fixed_submit(&mut visual, "PageDown");
    assert!(bounds(&mut visual, "question-choice-0-0").top() < first_option.top());

    assert_other_focused(&mut visual);
    visual.simulate_keystrokes("pageup");
    redraw_with_fixed_submit(&mut visual, "PageUp");
    assert_eq!(bounds(&mut visual, "question-choice-0-0"), first_option);
}

#[gpui_kit::test]
fn releasing_a_click_on_a_replacement_question_does_not_select_its_option(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        for id in ["first", "second"] {
            let questions = json!([{"question":id,"options":[{"label":"Yes"}]}]);
            chat.session
                .main
                .apply(&build_question_request(id, questions));
        }
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    let at = visual.debug_bounds("question-choice-0-0").unwrap().center();
    visual.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
    chat.update(&mut visual, |chat, cx| {
        chat.session.main.close_questions("first");
        cx.notify();
    });
    draw(&mut visual, window);
    assert!(
        visual
            .debug_bounds("question-choice-0-0")
            .unwrap()
            .contains(&at)
    );
    visual.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
    let selected = |visual: &gpui_kit::VisualTestContext| {
        chat.read_with(visual, |chat, _| {
            let form = &chat.questions.as_ref().unwrap().form;
            assert_eq!(form.request.id, "second");
            form.is_selected(0, "Yes")
        })
    };
    assert!(!selected(&visual));
    visual.simulate_click(at, Default::default());
    assert!(selected(&visual));
}

#[gpui_kit::test]
fn a_dismissed_questions_form_cannot_answer_cancel_or_abort_before_repaint(
    cx: &mut TestAppContext,
) {
    for key in ["ctrl-enter", "escape"] {
        check_withdrawn_question_key(cx, key);
    }
}

fn check_withdrawn_question_key(cx: &mut TestAppContext, key: &str) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        start_two_questions(chat);
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_input(window, "old answer");
    draw(cx, window);
    chat.update(cx, |chat, _| {
        chat.session
            .main
            .apply(&json!({"type":"extension_ui_dismiss", "id":"first"}));
    });
    cx.simulate_keystrokes(window, key);
    let sent = |cx: &mut TestAppContext| chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let frames = sent(cx);
    assert!(frames.is_empty(), "{key} sent {frames:?} after dismissal");
    chat.read_with(cx, |chat, _| {
        assert!(chat.session.main.is_running());
        assert_eq!(chat.session.main.active_questions().unwrap().id, "second");
    });
    draw(cx, window);
    cx.simulate_input(window, "new answer");
    cx.simulate_keystrokes(window, "ctrl-enter");
    let frames = sent(cx);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0]["command"],
        json!({"type":"extension_ui_response", "id":"second", "answers":{"second":"new answer"}})
    );
}

fn start_two_questions(chat: &mut ChatView) {
    chat.links.clear();
    chat.session.main.apply(&json!({"type":"agent_start"}));
    for id in ["first", "second"] {
        chat.session.main.apply(&json!({"type":"extension_ui_request", "method":"questions", "id":id, "questions":[{"question":id}]}));
    }
}

/// The report: with an `ask_questions` form above the composer, typing
/// "run 2 tests" in the composer picked option 2 and lost the "2".
/// Digits pick options only while the form has the keyboard.
#[gpui_kit::test]
fn digits_typed_in_the_composer_stay_text_while_a_questions_form_shows(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.session
            .main
            .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "questions": [{"question": "Which?",
                "options": [{"label": "A"}, {"label": "B"}]}]}));
    });
    draw(cx, window);
    let picked = |cx: &mut TestAppContext| {
        chat.read_with(cx, |chat, _| {
            let form = &chat.questions.as_ref().unwrap().form;
            form.is_selected(0, "B")
        })
    };
    cx.update_window(window, |_, window, cx| {
        let input = chat.read(cx).input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    })
    .unwrap();
    draw(cx, window);

    cx.simulate_keystrokes(window, "2");
    let typed = chat.read_with(cx, |chat, cx| chat.input.read(cx).value().to_string());
    assert_eq!(typed, "2");
    assert!(!picked(cx));

    // In the form itself the digit picks.
    cx.update_window(window, |_, window, cx| {
        let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].clone();
        other.update(cx, |input, cx| input.focus(window, cx));
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(window, "2");
    assert!(picked(cx));
}

/// With the empty Other field focused by default, Down moves the
/// highlight to the first option and Enter picks it, inserting no text.
/// Up then wraps from the pick to the last option. Starting text with
/// Shift+Enter makes the field own its keys again, so Up/Down move
/// the caret instead of the highlight.
#[gpui_kit::test]
fn option_keys_from_an_empty_focused_other(cx: &mut TestAppContext) {
    use gpui_kit::Focusable as _;
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.session
            .main
            .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "questions": [{"question": "Which?",
                "options": [{"label": "A"}, {"label": "B"}]}]}));
    });
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].clone();
        assert!(other.read(cx).focus_handle(cx).is_focused(window));
        assert_eq!(other.read(cx).value(), "");
    })
    .unwrap();
    cx.simulate_keystrokes(window, "down enter");
    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().unwrap();
        assert!(panel.form.is_selected(0, "A"));
        assert!(!panel.form.is_selected(0, "B"));
        assert_eq!(panel.inputs[0].read(cx).value(), "");
        assert_eq!(panel.form.answers()["Which?"], "A");
    });
    // Single-choice keeps the highlight on the picked option, so Up wraps
    // to B and Enter picks it instead.
    cx.simulate_keystrokes(window, "up enter");
    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().unwrap();
        assert!(panel.form.is_selected(0, "B"));
        assert!(!panel.form.is_selected(0, "A"));
        assert_eq!(panel.inputs[0].read(cx).value(), "");
        assert_eq!(panel.form.answers()["Which?"], "B");
    });
    // Shift+Enter starts multiline text: the field now owns Up/Down for
    // caret movement, and the text becomes the answer over the pick.
    cx.simulate_keystrokes(window, "a shift-enter b");
    draw(cx, window);
    cx.simulate_keystrokes(window, "up x down y");
    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().unwrap();
        assert_eq!(panel.inputs[0].read(cx).value(), "ax\nby");
        assert!(!panel.form.is_selected(0, "A"));
        assert!(!panel.form.is_selected(0, "B"));
        assert_eq!(panel.form.answers()["Which?"], "ax\nby");
    });
}

#[gpui_kit::test]
fn ctrl_enter_sends_the_pick_from_empty_other(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        let questions = json!([{"question":"Which?", "options":[{"label":"A"}, {"label":"B"}]}]);
        chat.session
            .main
            .apply(&build_question_request("pick", questions));
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "1");
    draw(cx, window);
    cx.simulate_keystrokes(window, "ctrl-enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_eq!(
        frames[0]["command"],
        json!({"type":"extension_ui_response", "id":"pick", "answers":{"Which?":"A"}})
    );
}

#[gpui_kit::test]
fn up_and_down_move_the_caret_in_a_free_text_question(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.session.main.apply(
            &json!({"type":"extension_ui_request", "id":"notes", "method":"questions",
                "questions":[{"question":"Release notes?"}]}),
        );
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_keystrokes(window, "a shift-enter b");
    draw(cx, window);
    cx.simulate_keystrokes(window, "up x down y");
    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().unwrap();
        assert_eq!(panel.inputs[0].read(cx).value(), "ax\nby");
    });
}

#[gpui_kit::test]
fn typing_digits_in_an_answer_does_not_pick_another_questions_option(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    for (method, initial, expected) in [
        ("free", "v", "v2"),
        ("other", "v", "v2"),
        ("image", "secondary-v", "2"),
    ] {
        let options = if method == "free" {
            json!([])
        } else {
            json!([{"label":"Default"}])
        };
        chat.update(cx, |chat, cx| {
            let questions = json!([
                {"question":"Version?", "options":options},
                {"question":"Target?", "options":[{"label":"A"}, {"label":"B"}]}
            ]);
            chat.session
                .main
                .apply(&build_question_request(method, questions));
            cx.notify();
        });
        draw(cx, window);
        if method == "image" {
            put_answer_image_on_clipboard(cx);
        }
        cx.simulate_keystrokes(window, initial);
        draw(cx, window);
        cx.simulate_keystrokes(window, "2");
        draw(cx, window);
        chat.read_with(cx, |chat, cx| {
            let panel = chat.questions.as_ref().unwrap();
            assert_eq!(panel.inputs[0].read(cx).value(), expected, "{method}");
            if method == "image" {
                assert_eq!(panel.form.answers()["Version?"], "2 [image 1]");
            }
            assert!(!panel.form.is_selected(1, "B"));
        });
        cx.simulate_keystrokes(window, "escape");
        draw(cx, window);
    }
}

#[gpui_kit::test]
fn an_empty_inbox_does_not_display_the_sessions_question(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.session.main.apply(&json!({"type":"extension_ui_request", "id":"local", "method":"questions", "questions":[{"question":"Which build?"}]}));
            cx.notify();
        });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("question-text-0").is_some());
    visual.simulate_keystrokes("a");
    visual.update(|window, cx| chat.update(cx, |chat, cx| chat.toggle_inbox_view(window, cx)));
    draw(&mut visual, window);
    assert!(
        visual.debug_bounds("question-text-0").is_none(),
        "no Inbox item is selected"
    );
    visual.simulate_keystrokes("ctrl-enter");
    chat.read_with(&visual, |chat, _| {
        assert!(
            chat.session.main.active_questions().is_some(),
            "a hidden answer must not be submitted"
        )
    });
    visual.simulate_keystrokes("escape");
    draw(&mut visual, window);
    assert!(
        visual.debug_bounds("question-text-0").is_some(),
        "the transcript request is still pending"
    );
    visual.simulate_keystrokes("b");
    chat.read_with(&visual, |chat, cx| {
        assert_eq!(
            chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
            "ab"
        )
    });
}

/// The report: a long question was bold from start to end, and the option
/// descriptions were a separate list that repeated the labels.
#[gpui_kit::test]
fn a_question_separates_its_details_and_describes_each_option_under_its_key(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    let long = "Several sentences of context before the choice. ".repeat(6);
    let questions = json!([
        {"question": "Merge the fix?\n\nWhy: it stops false failures.\n\nRisk: low.",
         "options": [{"label": "Yes", "description": "I merge it."},
                     {"label": "No", "description": "It stays open."}]},
        {"question": "Ship it?", "options": [{"label": "Yes"}, {"label": "No"}]},
        {"question": long, "options": []}]);
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(build_question_request("q", questions), cx);
    });
    draw(cx, window);
    let mut visual = VisualTestContext::from_window(window, cx);
    let mut bounds = |id: &'static str| visual.debug_bounds(id);

    assert!(bounds("question-details-0").unwrap().top() > bounds("question-text-0").unwrap().top());
    assert!(
        bounds("question-details-1").is_none(),
        "a short question is all lead"
    );
    assert_eq!(
        bounds("question-details-2").unwrap().top(),
        bounds("question-text-2").unwrap().top(),
        "a long paragraph has no lead"
    );
    let [first, first_text, second, second_text] = [
        "question-choice-0-0",
        "question-description-0-0",
        "question-choice-0-1",
        "question-description-0-1",
    ]
    .map(|id| bounds(id).unwrap());
    for (option, text) in [(first, first_text), (second, second_text)] {
        assert!(option.contains(&text.origin) && option.bottom() >= text.bottom());
    }
    assert!(first.bottom() <= second.top());
    assert_eq!(first.size.width, second.size.width);
    assert_eq!(
        bounds("question-choice-1-0").unwrap().top(),
        bounds("question-choice-1-1").unwrap().top(),
        "options without descriptions share a line"
    );
}

/// The report: a question's text could not be copied. A drag over it
/// selects it, and Ctrl+C copies it.
#[gpui_kit::test]
fn a_question_text_can_be_selected_and_copied(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let questions = json!([{"question": "Load the extension via vivaldi://extensions?",
            "options": [{"label": "Worked", "description": "the sign-in passed"}]}]);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.session
            .main
            .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "toolCallId": "call-1", "questions": questions}));
    });
    draw(cx, window);
    let mut cx = gpui_kit::VisualTestContext::from_window(window, cx);
    let text = cx.debug_bounds("question-text-0").expect("question text");
    let (start, end) = (
        gpui::point(text.left() + gpui::px(1.), text.center().y),
        gpui::point(text.right() - gpui::px(1.), text.center().y),
    );
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    // Copy is Cmd+C on macOS, Ctrl+C elsewhere.
    cx.simulate_keystrokes("secondary-c");
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(
        copied.as_deref(),
        Some("Load the extension via vivaldi://extensions?")
    );
}

/// The description is part of the option: a click on it picks the option, and
/// a drag over it only selects its text. The answer field keeps the keyboard.
#[gpui_kit::test]
fn a_click_on_a_description_picks_its_option_and_a_drag_copies_it(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let questions = json!([{"question": "Reply?", "options": [
        {"label": "Now (Recommended)", "description": "Thank you for the report"},
        {"label": "Later", "description": "Post nothing"}]}]);
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(build_question_request("q", questions), cx);
    });
    draw(cx, window);
    let mut cx = VisualTestContext::from_window(window, cx);
    let picked = |cx: &VisualTestContext, label: &str| {
        chat.read_with(cx, |chat, _| {
            chat.questions.as_ref().unwrap().form.is_selected(0, label)
        })
    };
    let text = cx.debug_bounds("question-description-0-0").unwrap();
    let start = gpui::point(text.left() + gpui::px(1.), text.center().y);
    let end = gpui::point(text.right() - gpui::px(1.), text.center().y);
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    assert!(!picked(&cx, "Now (Recommended)"));
    cx.simulate_keystrokes("secondary-c");
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(copied.as_deref(), Some("Thank you for the report"));

    cx.simulate_click(start, Default::default());
    assert!(
        picked(&cx, "Now (Recommended)"),
        "the full label is the answer"
    );
}

fn build_listed_question_update(revision: u64, question: Value) -> Value {
    json!({"type":"question_updated", "revision":revision, "question":question})
}

#[gpui_kit::test]
fn closing_one_listed_question_shows_the_next_without_answering_either(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            chat.links.clear();
            for (revision, id) in [(10, "first"), (11, "second")] {
                let question = json!({"questionId":id, "sessionId":"s1", "createdAt":revision, "review":"none", "state":"pending", "questions":[{"question":id}]});
                chat.hosts.receive(0, build_listed_question_update(revision, question));
            }
            cx.notify();
        });
    draw(cx, window);
    let shown = |cx: &TestAppContext| {
        chat.read_with(cx, |chat, _| {
            chat.questions.as_ref().map(|p| p.form.request.id.clone())
        })
    };
    assert_eq!(shown(cx).as_deref(), Some("first"));
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    assert_eq!(shown(cx).as_deref(), Some("second"));
    cx.simulate_keystrokes(window, "escape");
    draw(cx, window);
    assert_eq!(shown(cx), None);
    chat.update(cx, |chat, _| {
        assert_eq!(chat.hosts.inbox_count(), 2);
        assert!(
            !chat
                .hosts
                .take_outbox(0)
                .iter()
                .any(|f| f["type"] == "answer_question")
        );
    });
}

#[gpui_kit::test]
fn cycling_between_listed_questions_does_not_copy_an_answer_to_another_session(
    cx: &mut TestAppContext,
) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
            for (revision, session) in [(10, "build"), (11, "release")] {
                let question = json!({"questionId":format!("{session}:q"), "sessionId":session, "toolCallId":"call-1", "createdAt":revision, "state":"pending", "review":"none", "questions":[{"question":"Notes?"}]});
                chat.hosts.receive(0, build_listed_question_update(revision, question));
            }
            chat.open_next_question(cx);
        });
    draw(cx, window);
    cx.simulate_keystrokes(window, "d r a f t");
    let displayed = |cx: &TestAppContext| {
        chat.read_with(cx, |chat, cx| {
            let panel = chat.questions.as_ref().unwrap();
            (
                panel.form.request.id.clone(),
                panel.inputs[0].read(cx).value().to_string(),
            )
        })
    };
    assert_eq!(displayed(cx), ("build:q".into(), "draft".into()));
    chat.update(cx, |chat, cx| chat.open_next_question(cx));
    draw(cx, window);
    assert_eq!(displayed(cx), ("release:q".into(), String::new()));
}

#[gpui_kit::test]
fn another_sessions_or_child_agents_question_cannot_inherit_a_live_draft(cx: &mut TestAppContext) {
    for (session, agent) in [("other", None), ("s1", Some("worker"))] {
        assert_inbox_question_starts_blank(cx, session, agent);
    }
}

fn assert_inbox_question_starts_blank(cx: &mut TestAppContext, session: &str, agent: Option<&str>) {
    let (window, chat) = open_chat(cx);
    let id = format!("{session}:listed");
    let questions = json!([{"question":"Notes?"}]);
    chat.update(cx, |chat, cx| {
            chat.session.main.apply(&json!({"type":"extension_ui_request", "id":"q", "method":"questions", "toolCallId":"call-1", "questions":questions}));
            chat.hosts.receive(0, json!({"type":"question_updated", "revision":10, "question":{
                "questionId":id, "sessionId":session, "agentId":agent, "toolCallId":"call-1", "state":"pending", "review":"escalated", "questions":questions}}));
            cx.notify();
        });
    draw(cx, window);
    cx.simulate_keystrokes(window, "x");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(
            chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
            "x"
        )
    });
    chat.update(cx, |chat, cx| chat.open_next_question(cx));
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().unwrap();
        assert_eq!(panel.form.request.id, id);
        assert_eq!(panel.inputs[0].read(cx).value(), "");
    });
}

/// A reattach clears the session's questions queue; the request comes
/// back from the server's list as `s1:q1`, and the form was rebuilt,
/// dropping the typed answer. It now keeps the form and answers through
/// the server.
#[gpui_kit::test]
fn a_reattach_keeps_the_answer_typed_in_an_open_questions_form(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let questions = json!([{"question": "Which?", "options": [{"label": "A"}]}]);
    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.session
            .main
            .apply(&json!({"type": "extension_ui_request", "id": "q1",
                "method": "questions", "toolCallId": "call-1", "questions": questions}));
    });
    draw(cx, window);
    cx.update_window(window, |_, window, cx| {
        let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].clone();
        other.update(cx, |input, cx| input.set_value("neither", window, cx));
    })
    .unwrap();

    chat.update(cx, |chat, cx| {
        cx.notify();
        chat.session.main.restore_dialogs(&[]);
        chat.hosts.receive(
            0,
            json!({"type": "question_updated", "revision": 10,
                "question": {"questionId": "s1:q1", "sessionId": "s1", "agentId": null,
                "toolCallId": "call-1", "blocking": true, "createdAt": "2026-11-28T10:00:00Z",
                "state": "pending", "review": "none", "answerable": true,
                "questions": questions}}),
        );
    });
    draw(cx, window);

    chat.read_with(cx, |chat, cx| {
        let panel = chat.questions.as_ref().expect("the form stays open");
        assert_eq!(panel.inputs[0].read(cx).value(), "neither");
        assert_eq!(
            (panel.inbox, panel.form.request.id.as_str()),
            (Some(0), "s1:q1"),
            "answered through the server"
        );
    });
}

#[test]
fn a_dialog_and_its_server_listing_are_one_request() {
    use crate::questions::QuestionsRequest;
    let request = |id: &str, call: Option<&str>| QuestionsRequest {
        id: id.into(),
        questions: Vec::new(),
        tool_call_id: call.map(str::to_owned),
    };
    let same = super::questions_panel::same_request;
    assert!(same(&request("q1", None), &request("s1:q1", None)));
    assert!(same(&request("q1", Some("c")), &request("s1:x", Some("c"))));
    assert!(!same(&request("q1", None), &request("s1:q12", None)));
    assert!(!same(
        &request("q1", Some("c")),
        &request("s1:q1", Some("d"))
    ));
}

fn navigation_form(counts: &[usize]) -> crate::questions::QuestionsForm {
    crate::questions::QuestionsForm::new(crate::questions::QuestionsRequest {
        id: "q".to_owned(),
        questions: counts
            .iter()
            .enumerate()
            .map(|(i, &n)| crate::questions::Question {
                question: format!("Q{i}?"),
                header: None,
                image: None,
                options: (0..n)
                    .map(|o| crate::questions::Choice {
                        label: format!("option {o}"),
                        description: None,
                        image: None,
                    })
                    .collect(),
                multi_select: false,
            })
            .collect(),
        tool_call_id: None,
    })
}

#[test]
fn a_digit_picks_in_the_highlighted_or_first_unanswered_question() {
    use super::questions_panel::numbered_option;
    let mut form = navigation_form(&[3, 2]);
    assert_eq!(numbered_option(&form, None, 2), Some((0, 1)));
    form.choose(0, "option 0");
    assert_eq!(numbered_option(&form, None, 2), Some((1, 1)));
    assert_eq!(numbered_option(&form, Some((0, 0)), 3), Some((0, 2)));
    assert_eq!(numbered_option(&form, None, 3), None);
    form.choose(1, "option 0");
    assert_eq!(numbered_option(&form, None, 1), Some((0, 0)));
    // A cursor past the last question picks nothing instead of panicking.
    assert_eq!(numbered_option(&form, Some((9, 0)), 1), None);
    assert_eq!(numbered_option(&navigation_form(&[]), None, 1), None);
}

#[test]
fn up_down_walk_every_question_option_and_wrap() {
    // Question 0 has two options, question 1 none (free text), question 2 one.
    let questions = navigation_form(&[2, 0, 1]).request.questions;
    assert_eq!(step_option(&questions, None, true), Some((0, 0)));
    assert_eq!(step_option(&questions, None, false), Some((2, 0)));
    assert_eq!(step_option(&questions, Some((0, 0)), true), Some((0, 1)));
    assert_eq!(step_option(&questions, Some((0, 1)), true), Some((2, 0)));
    assert_eq!(step_option(&questions, Some((2, 0)), true), Some((0, 0)));
    assert_eq!(step_option(&questions, Some((0, 0)), false), Some((2, 0)));
    assert_eq!(step_option(&questions, Some((2, 0)), false), Some((0, 1)));
    assert_eq!(step_option(&questions, Some((0, 1)), false), Some((0, 0)));
    assert_eq!(step_option(&questions, Some((1, 0)), false), Some((2, 0)));
    // A stale cursor (past the last question, or past a question's options)
    // steps as if there were no cursor.
    assert_eq!(step_option(&questions, Some((9, 0)), true), Some((0, 0)));
    assert_eq!(step_option(&questions, Some((9, 0)), false), Some((2, 0)));
    assert_eq!(step_option(&questions, Some((2, 9)), true), Some((0, 0)));
    assert_eq!(step_option(&questions, Some((2, 9)), false), Some((2, 0)));
    assert_eq!(step_option(&questions[1..2], None, true), None);
    assert_eq!(step_option(&[], None, true), None);
    assert_eq!(step_option(&[], None, false), None);
}

/// The report: while the open session's question came from the server's list
/// (asked before this client attached, or by its child agent), the prompt box
/// was gone. Only a question opened from the Inbox replaces it.
#[gpui_kit::test]
fn the_composer_stays_while_the_open_sessions_listed_question_shows(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let question = json!({"questionId":"listed", "sessionId":"s1", "createdAt":10, "review":"none",
            "state":"pending", "questions":[{"question":"Which magazine rule?"}]});
        chat.hosts.receive(0, build_listed_question_update(10, question));
        cx.notify();
    });
    draw(cx, window);
    let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(visual.debug_bounds("question-text-0").is_some());
    assert!(
        visual.debug_bounds("composer-enter-mode").is_some(),
        "the prompt box shows below the question"
    );
}

/// Pasting an image into a question's Other field answers the question
/// with the image alone; removing the image takes the answer back. The
/// composer's attachments are not involved, and pasting text still
/// types into the field.
#[gpui_kit::test]
fn an_image_pasted_into_the_other_field_completes_the_form_until_it_is_removed(
    cx: &mut TestAppContext,
) {
    use base64::Engine as _;
    use gpui_kit::{ClipboardItem, Image, ImageFormat};

    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        let questions = json!([{"question": "What does the screenshot show?",
            "options": [{"label": "Default"}]}]);
        chat.session
            .main
            .apply(&build_question_request("q-image", questions));
        cx.notify();
    });
    draw(cx, window);
    let files_before = chat.read_with(cx, |chat, _| chat.composer.files.clone());
    let complete = |cx: &TestAppContext| {
        chat.read_with(cx, |chat, _| {
            chat.questions.as_ref().unwrap().form.is_complete()
        })
    };
    assert!(!complete(cx));

    let png = base64::engine::general_purpose::STANDARD
        .decode(ANSWER_PNG)
        .unwrap();
    let image = Image::from_bytes(ImageFormat::Png, png);
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
    cx.simulate_keystrokes(window, "secondary-v");
    draw(cx, window);

    assert!(complete(cx), "the image alone answers the question");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.composer.files, files_before);
        assert_eq!(chat.input.read(cx).value(), "");
        assert_eq!(
            chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
            ""
        );
    });
    {
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(
            visual.debug_bounds("question-image-remove-0-0").is_some(),
            "the pasted image shows its remove control"
        );
    }

    click(cx, window, "question-image-remove-0-0");
    draw(cx, window);
    assert!(!complete(cx), "removing the image takes the answer back");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.composer.files, files_before);
        assert_eq!(chat.input.read(cx).value(), "");
    });
    {
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        assert!(visual.debug_bounds("question-image-remove-0-0").is_none());
    }

    // Text paste still types into the Other field.
    cx.update_window(window, |_, window, cx| {
        let other = chat.read(cx).questions.as_ref().unwrap().inputs[0].clone();
        other.update(cx, |input, cx| input.focus(window, cx));
    })
    .unwrap();
    draw(cx, window);
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("looks fine".into())));
    cx.simulate_keystrokes(window, "secondary-v");
    draw(cx, window);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(
            chat.questions.as_ref().unwrap().inputs[0].read(cx).value(),
            "looks fine"
        );
        assert_eq!(chat.composer.files, files_before);
        assert_eq!(chat.input.read(cx).value(), "");
    });
    assert!(complete(cx));
}

const ANSWER_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8DwHwQBEPgD/U6VwW8AAAAASUVORK5CYII=";

pub(in crate::app) fn put_answer_image_on_clipboard(cx: &mut TestAppContext) {
    use base64::Engine as _;
    use gpui_kit::{ClipboardItem, Image, ImageFormat};
    let png = base64::engine::general_purpose::STANDARD
        .decode(ANSWER_PNG)
        .unwrap();
    let image = Image::from_bytes(ImageFormat::Png, png);
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
}

#[gpui_kit::test]
fn other_image_limits_apply_to_the_whole_form(cx: &mut TestAppContext) {
    use gpui_kit::{ClipboardItem, Image, ImageFormat};
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.hosts.take_outbox(0);
        chat.session.main.apply(&build_question_request(
            "q",
            json!([{"question":"First?"},{"question":"Second?"}]),
        ));
        cx.notify();
    });
    draw(cx, window);
    let oversized = Image::from_bytes(ImageFormat::Png, vec![0; 4 * 1024 * 1024 + 1]);
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&oversized)));
    cx.simulate_keystrokes(window, "secondary-v");
    put_answer_image_on_clipboard(cx);
    cx.simulate_keystrokes(window, "secondary-v");
    cx.update_window(window, |_, window, cx| {
        let second = chat.read(cx).questions.as_ref().unwrap().inputs[1].clone();
        second.update(cx, |input, cx| input.focus(window, cx));
    })
    .unwrap();
    draw(cx, window);
    cx.simulate_keystrokes(
        window,
        "secondary-v secondary-v secondary-v secondary-v ctrl-enter",
    );
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let response = &frames[0]["command"];
    assert_eq!(
        response["answers"],
        json!({"First?":"[image 1]","Second?":"[image 2] [image 3] [image 4]"})
    );
    assert_eq!(response["images"].as_array().unwrap().len(), 4);
    assert_eq!(response["images"][3]["question"], "Second?");
}

#[gpui_kit::test]
fn quick_replies_fill_editable_answers_without_submitting(cx: &mut TestAppContext) {
    for inbox in [false, true] {
        let (window, chat) = open_chat(cx);
        let questions =
            json!([{"question":"Why?","options":[{"label":"A"}]},{"question":"Which?"}]);
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts.take_outbox(0);
            if inbox {
                let question = json!({"questionId":"s1:q1","sessionId":"s1","createdAt":10,"state":"pending","review":"none","answerable":true,"questions":questions});
                chat.hosts.receive(0, build_listed_question_update(10, question));
            } else {
                chat.session.main.apply(&build_question_request("q1", questions));
            }
            cx.notify();
        });
        draw(cx, window);
        click(cx, window, "quick-restriction-0");
        cx.simulate_input(window, " x");
        click(cx, window, "quick-decide-1");
        draw(cx, window);
        assert!(
            chat.update(cx, |chat, _| chat.hosts.take_outbox(0))
                .is_empty()
        );
        cx.simulate_keystrokes(window, "ctrl-enter");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(frames.len(), 1, "{frames:?}");
        let response = if inbox {
            &frames[0]
        } else {
            &frames[0]["command"]
        };
        assert_eq!(
            response["answers"],
            json!({
                "Why?":"Where does this restriction come from? It shouldn’t exist. x",
                "Which?":"Choose the best answer based on the available evidence and proceed."
            })
        );
    }
}

#[gpui_kit::test]
fn image_answers_follow_the_question_on_live_and_inbox_routes(cx: &mut TestAppContext) {
    use base64::Engine as _;
    use gpui_kit::{ClipboardItem, Image, ImageFormat};
    for inbox in [false, true] {
        let (window, chat) = open_chat(cx);
        let questions = json!([{"question":"Which?","options":[{"label":"A"}]}]);
        chat.update(cx, |chat,cx| {
            chat.links.clear();
            chat.hosts.take_outbox(0);
            if inbox {
                chat.hosts.receive(0,json!({"type":"question_updated","revision":10,"question":{"questionId":"s1:q1","sessionId":"s1","agentId":null,"blocking":true,"createdAt":"2026-11-28T10:00:00Z","state":"pending","review":"none","answerable":true,"questions":questions}}));
            } else { chat.session.main.apply(&build_question_request("q1",questions)); }
            cx.notify();
        });
        draw(cx, window);
        if inbox {
            cx.simulate_keystrokes(window, "x");
        }
        let image = Image::from_bytes(
            ImageFormat::Png,
            base64::engine::general_purpose::STANDARD
                .decode(ANSWER_PNG)
                .unwrap(),
        );
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
        cx.simulate_keystrokes(window, "secondary-v ctrl-enter");
        let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
        assert_eq!(frames.len(), 1, "{frames:?}");
        let response = if inbox {
            assert_eq!(frames[0]["questionId"], "s1:q1");
            &frames[0]
        } else {
            &frames[0]["command"]
        };
        assert_eq!(
            response["answers"]["Which?"],
            if inbox { "x [image 1]" } else { "[image 1]" }
        );
        assert_eq!(
            response["images"],
            json!([{"question":"Which?","mimeType":"image/png","data":ANSWER_PNG}])
        );
    }
}

fn prompt_text(chat: &Entity<ChatView>, cx: &TestAppContext) -> String {
    chat.read_with(cx, |chat, cx| chat.input.read(cx).value().to_string())
}

fn shown_messages(cx: &mut TestAppContext, window: AnyWindowHandle) -> usize {
    use gpui_kit::component::WindowExt as _;
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .unwrap()
}

/// An agent can withdraw its own question while the user types the answer.
#[gpui_kit::test]
fn an_answer_typed_for_a_withdrawn_live_question_moves_to_the_prompt_box(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let ask = json!({"type":"extension_ui_request", "method":"questions", "id":"first",
        "questions":[{"question":"Which port?"}]});
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.session.main.apply(&ask);
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_input(window, "use 8080");
    chat.update(cx, |chat, cx| {
        chat.apply_rpc(json!({"type":"extension_ui_dismiss", "id":"first"}), cx);
        cx.notify();
    });
    cx.simulate_keystrokes(window, "ctrl-enter");
    draw(cx, window);
    assert_eq!(prompt_text(&chat, cx), "Which port?\nuse 8080");
    cx.simulate_keystrokes(window, "1");
    assert_eq!(prompt_text(&chat, cx), "Which port?\nuse 80801");
    assert_eq!(shown_messages(cx, window), 1);
    chat.update(cx, |chat, _| {
        assert!(chat.questions.is_none());
        assert!(chat.hosts.take_outbox(0).is_empty(), "nothing was sent");
    });
}

/// The withdrawal and the answer can cross on their way.
#[gpui_kit::test]
fn a_refused_live_answer_moves_to_the_prompt_box(cx: &mut TestAppContext) {
    let (window, chat) = open_chat(cx);
    let ask = json!({"type":"extension_ui_request", "method":"questions", "id":"first",
        "questions":[{"question":"Which port?"}]});
    chat.update(cx, |chat, cx| {
        chat.links.clear();
        chat.session.main.apply(&ask);
        cx.notify();
    });
    draw(cx, window);
    cx.simulate_input(window, "use 8080");
    cx.simulate_keystrokes(window, "ctrl-enter");
    let sent = chat
        .update(cx, |chat, _| chat.hosts.take_outbox(0))
        .remove(0);
    // The hub accepts the envelope; the worker's own response inside refuses.
    let error = "This question is no longer open: it was withdrawn or answered elsewhere";
    let refusal = json!({"type":"response", "id":sent["id"], "command":"session_rpc", "success":true,
        "data":{"response":{"id":"first", "type":"response", "command":"extension_ui_response",
            "success":false, "error":error}}});
    chat.update(cx, |chat, cx| {
        for event in chat.hosts.receive(0, refusal) {
            chat.on_hub_event(0, event, cx);
        }
    });
    draw(cx, window);
    assert_eq!(prompt_text(&chat, cx), "Which port?\nuse 8080");
    assert_eq!(shown_messages(cx, window), 1);
}

/// The text goes to the session that asked, not to the open one.
#[gpui_kit::test]
fn an_answer_to_a_closed_inbox_question_moves_to_its_own_session(cx: &mut TestAppContext) {
    for sent_first in [false, true] {
        let (window, chat) = open_chat(cx);
        let question = |state: &str| {
            json!({"questionId":"release:q", "sessionId":"release", "originSessionId":"release",
                "agentId":null, "toolCallId":"toolu_1", "blocking":false,
                "questions":[{"question":"Notes?"}], "createdAt":"2026-12-22T10:44:28.720Z",
                "state":state, "review":"none", "answerable":state == "pending"})
        };
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts
                .receive(0, build_listed_question_update(10, question("pending")));
            chat.open_next_question(cx);
        });
        draw(cx, window);
        cx.simulate_input(window, "ship it");
        let reply = if sent_first {
            cx.simulate_keystrokes(window, "ctrl-enter");
            let sent = chat
                .update(cx, |chat, _| chat.hosts.take_outbox(0))
                .remove(0);
            assert_eq!(sent["type"], "answer_question");
            json!({"type":"response", "id":sent["id"], "command":"answer_question", "success":false,
                "error":{"code":"not_found", "message":"Question not found"}})
        } else {
            build_listed_question_update(11, question("cancelled"))
        };
        chat.update(cx, |chat, cx| {
            for event in chat.hosts.receive(0, reply) {
                chat.on_hub_event(0, event, cx);
            }
            cx.notify();
        });
        draw(cx, window);
        assert_eq!(prompt_text(&chat, cx), "", "the open session's prompt box");
        chat.read_with(cx, |chat, _| {
            assert!(chat.questions.is_none());
            let owner = super::hosts::Selected {
                host: 0,
                session_id: "release".into(),
            };
            assert_eq!(
                chat.composer.composer_restores[&Some(owner)],
                "Notes?\nship it"
            );
        });
        assert_eq!(shown_messages(cx, window), 1);
    }
}

/// The server lists a live question too, and the two notices of its
/// withdrawal arrive in either order.
#[gpui_kit::test]
fn a_withdrawn_live_question_that_is_also_listed_closes_once(cx: &mut TestAppContext) {
    for dismissed_first in [true, false] {
        let (window, chat) = open_chat(cx);
        let listed = |state: &str| {
            json!({"questionId":"s1:first", "sessionId":"s1", "originSessionId":"s1",
                "agentId":null, "toolCallId":"toolu_1", "blocking":false,
                "questions":[{"question":"Tea?"}], "createdAt":"2026-12-22T10:44:28.720Z",
                "state":state, "review":"none", "answerable":state == "pending"})
        };
        let ask = json!({"type":"extension_ui_request", "method":"questions", "id":"first",
            "toolCallId":"toolu_1", "questions":[{"question":"Tea?"}]});
        chat.update(cx, |chat, cx| {
            chat.links.clear();
            chat.hosts
                .receive(0, build_listed_question_update(10, listed("pending")));
            chat.session.main.apply(&ask);
            cx.notify();
        });
        draw(cx, window);
        cx.simulate_input(window, "green");
        for dismiss in [dismissed_first, !dismissed_first] {
            chat.update(cx, |chat, cx| {
                if dismiss {
                    chat.apply_rpc(json!({"type":"extension_ui_dismiss", "id":"first"}), cx);
                } else {
                    let update = build_listed_question_update(11, listed("cancelled"));
                    for event in chat.hosts.receive(0, update) {
                        chat.on_hub_event(0, event, cx);
                    }
                }
                cx.notify();
            });
            draw(cx, window);
        }
        assert_eq!(
            prompt_text(&chat, cx),
            "Tea?\ngreen",
            "dismissed first: {dismissed_first}"
        );
        assert_eq!(shown_messages(cx, window), 1);
        chat.read_with(cx, |chat, _| {
            assert!(chat.questions.is_none());
            assert_eq!(chat.hosts.inbox_count(), 0);
        });
    }
}
