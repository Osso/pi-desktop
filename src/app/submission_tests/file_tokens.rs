//! File token completion and suggestions.

use super::*;

#[gpui_kit::test]
fn enter_sends_a_prompt_after_completing_its_final_file_token(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fixture_file(dir.path(), "report.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
    });
    draw(cx, window);
    cx.update(|cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "Review:\n  @rep".into(),
        ))
    });
    cx.simulate_keystrokes(window, "secondary-v");
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Review:\n  @rep")
    });
    cx.simulate_keystrokes(window, "enter");
    chat.update(cx, |chat, cx| {
        assert_eq!(chat.input.read(cx).value(), "Review:\n  @report.txt ");
        assert!(
            chat.hosts.take_outbox(0).is_empty(),
            "completion sent a request"
        );
    });
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let prompts: Vec<_> = frames
        .iter()
        .filter(|f| f["command"]["type"] == "prompt")
        .collect();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["command"]["message"], "Review:\n  @report.txt");
}

#[gpui_kit::test]
fn a_remote_session_sends_the_file_token_even_when_its_cwd_exists_locally(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fixture_file(dir.path(), "report-local-only.txt");
    let (window, chat) = open_chat(cx);
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = false;
        chat.hosts.list[0].sessions[0].cwd = dir.path().display().to_string();
    });
    draw(cx, window);
    cx.simulate_input(window, "Review @rep");
    cx.simulate_keystrokes(window, "enter");
    let frames = chat.update(cx, |chat, _| chat.hosts.take_outbox(0));
    let messages: Vec<_> = frames
        .iter()
        .map(|frame| &frame["command"])
        .filter(|command| command["type"] == "prompt")
        .map(|command| command["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["Review @rep"]);
}

#[gpui_kit::test]
fn file_suggestions_follow_the_query_and_the_working_directory(cx: &mut TestAppContext) {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    fixture_file(first.path(), "alpha-report.txt");
    fixture_file(first.path(), "alpha-notes.txt");
    fixture_file(second.path(), "beta-report.txt");
    let (window, chat) = open_chat(cx);
    let set_cwd = |chat: &mut super::ChatView, dir: &Path| {
        chat.hosts.list[0].sessions[0].cwd = dir.display().to_string();
    };
    chat.update(cx, |chat, _| {
        chat.links.clear();
        chat.hosts.list[0].local = true;
        set_cwd(chat, first.path());
    });
    draw(cx, window);
    cx.simulate_input(window, "see @rep");
    draw(cx, window);
    let shown = |cx: &mut TestAppContext, selector: &'static str| {
        let mut visual = gpui_kit::VisualTestContext::from_window(window, cx);
        visual.debug_bounds(selector).is_some()
    };
    assert!(
        shown(cx, "file-suggestion-alpha-report.txt")
            && !shown(cx, "file-suggestion-alpha-notes.txt")
    );
    fixture_file(first.path(), "late-report.txt");
    chat.update(cx, |_, cx| cx.notify());
    draw(cx, window);
    assert!(!shown(cx, "file-suggestion-late-report.txt"));
    cx.simulate_input(window, "z");
    draw(cx, window);
    assert!(
        !shown(cx, "file-suggestion-alpha-report.txt"),
        "@repz matches nothing"
    );
    cx.simulate_keystrokes(window, "backspace");
    draw(cx, window);
    assert!(shown(cx, "file-suggestion-late-report.txt"));
    chat.update(cx, |chat, cx| {
        set_cwd(chat, second.path());
        cx.notify();
    });
    draw(cx, window);
    assert!(
        shown(cx, "file-suggestion-beta-report.txt")
            && !shown(cx, "file-suggestion-alpha-report.txt")
    );
}
