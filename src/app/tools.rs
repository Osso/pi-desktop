//! Expanded work log entries: what the TUI's tool renderers show
//! (`packages/coding-agent/src/core/tools/*.ts`), drawn in T3 Code's chip
//! style. bash: command, output (the tail while running), exit code,
//! elapsed time, truncation; read: path and range, content; edit: the diff
//! from `details.diff`, else from the arguments; write: path and content;
//! ask_questions: questions and answers; spawn_agent: agent, prompt and
//! result; anything else: arguments and output.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::diffview;
use super::rows::RowContext;
use super::rpx;
use crate::theme::tokens;
use crate::transcript::{ToolRow, ToolStatus};
use crate::worklog;

/// Output lines a running command shows (the TUI's `BASH_PREVIEW_LINES`).
const RUNNING_LINES: usize = 5;
/// Input, output, content or diff lines an expanded entry shows.
const EXPANDED_LINES: usize = 400;

/// The box details sit in (`rounded-md border border-border/55 bg-background/75`).
fn detail_box(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .w_full()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(theme.border.opacity(0.55))
        .bg(theme.background.opacity(0.75))
        .font_family(theme.mono_font_family.clone())
        .text_size(rems(0.8125))
        .line_height(rpx(16.))
}

/// Preformatted lines in the detail box, `color` text.
fn block(text: String, color: Hsla) -> Div {
    div().px_2().py_1p5().text_color(color).child(text)
}

/// A strip of facts under a detail block: exit code, elapsed, truncation.
fn footer(items: Vec<(String, Hsla)>, cx: &App) -> Option<Div> {
    if items.is_empty() {
        return None;
    }
    let theme = cx.theme();
    Some(
        h_flex()
            .flex_wrap()
            .gap_x_3()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(theme.border.opacity(0.55))
            .text_size(rems(0.75))
            .children(
                items
                    .into_iter()
                    .map(|(text, color)| div().text_color(color).child(text)),
            ),
    )
}

/// The first `keep` lines, then a count of the rest.
fn head(text: &str, keep: usize) -> String {
    let mut lines = text.trim_end().lines();
    let mut shown = lines.by_ref().take(keep).collect::<Vec<_>>().join("\n");
    let hidden = lines.count();
    if hidden > 0 {
        shown.push_str("\n… ");
        shown.push_str(&worklog::plural(hidden, "more line"));
    }
    expand_tabs(shown)
}

/// The last `keep` lines, after a count of the earlier ones.
fn tail(text: &str, keep: usize) -> String {
    let mut lines = text.trim_end().lines();
    let mut last: Vec<_> = lines.by_ref().rev().take(keep).collect();
    last.reverse();
    let hidden = lines.count();
    let shown = expand_tabs(last.join("\n"));
    if hidden == 0 {
        shown
    } else {
        format!("… {}\n{shown}", worklog::plural(hidden, "earlier line"))
    }
}

fn expand_tabs(text: String) -> String {
    if text.contains('\t') {
        text.replace('\t', "    ")
    } else {
        text
    }
}

pub(super) fn render_thinking(text: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .pl_3()
        .border_l_2()
        .border_color(theme.border)
        .text_xs()
        .italic()
        .text_color(tokens::muted_text(cx))
        .child(text.to_owned())
        .into_any_element()
}

pub(super) fn render_details(
    tool: &ToolRow,
    expanded: bool,
    rcx: &RowContext,
    cx: &App,
) -> AnyElement {
    match tool.name.as_str() {
        "bash" => render_bash(tool, expanded, rcx, cx),
        "read" => render_read(tool, rcx, cx),
        "edit" => render_edit(tool, rcx, cx),
        "write" => render_write(tool, rcx, cx),
        "ask_questions" => render_questions(tool, cx),
        "spawn_agent" => render_spawn(tool, cx),
        _ => render_generic(tool, cx),
    }
}

fn output_color(tool: &ToolRow, cx: &App) -> Hsla {
    if tool.status == ToolStatus::Error {
        tokens::error(cx)
    } else {
        cx.theme().foreground.opacity(0.8)
    }
}

fn render_bash(tool: &ToolRow, expanded: bool, rcx: &RowContext, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let command = tool.args["command"].as_str().unwrap_or_default();
    let (output, exit_code) = worklog::bash_result(tool);
    let keep = if expanded {
        EXPANDED_LINES
    } else {
        RUNNING_LINES
    };
    let facts = bash_facts(tool, rcx, exit_code, cx);
    detail_box(cx)
        .child(block(format!("$ {command}"), theme.foreground.opacity(0.9)))
        .when(!output.is_empty(), |el| {
            el.child(
                block(tail(output, keep), output_color(tool, cx))
                    .border_t_1()
                    .border_color(theme.border.opacity(0.55)),
            )
        })
        .children(footer(facts, cx))
        .into_any_element()
}

fn bash_facts(
    tool: &ToolRow,
    rcx: &RowContext,
    exit_code: Option<i64>,
    cx: &App,
) -> Vec<(String, Hsla)> {
    let muted = tokens::muted_text(cx);
    let warning = cx.theme().warning_foreground;
    let details = tool.details();
    [
        exit_code.map(|code| {
            let color = if code == 0 { muted } else { tokens::error(cx) };
            (format!("exit {code}"), color)
        }),
        worklog::elapsed_ms(tool, rcx.now_ms)
            .map(|ms| (format!("Elapsed {}", worklog::format_elapsed(ms)), muted)),
        tool.args["timeout"]
            .as_u64()
            .map(|timeout| (format!("timeout {timeout}s"), muted)),
        bash_truncation_note(details).map(|text| (text, warning)),
        details["fullOutputPath"]
            .as_str()
            .map(|path| (format!("Full output: {path}"), warning)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Tool results include truncation counts; user shell commands report only a flag.
fn bash_truncation_note(details: &serde_json::Value) -> Option<String> {
    let truncation = &details["truncation"];
    if truncation["truncated"] != true {
        return (details["truncated"] == true).then(|| "Output truncated".to_owned());
    }
    let by_lines = truncation["truncatedBy"] == "lines";
    Some(truncation_note(truncation, by_lines))
}

fn truncation_note(truncation: &serde_json::Value, show_total: bool) -> String {
    let Some(shown) = truncation["outputLines"].as_u64() else {
        return "Output truncated".to_owned();
    };
    if show_total && let Some(total) = truncation["totalLines"].as_u64() {
        return format!(
            "Truncated: showing {shown} of {}",
            worklog::plural(total as usize, "line")
        );
    }
    format!(
        "Truncated: {} shown",
        worklog::plural(shown as usize, "line")
    )
}

fn render_read(tool: &ToolRow, rcx: &RowContext, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let facts = read_facts(tool, cx);
    detail_box(cx)
        .child(block(
            worklog::preview(tool, &rcx.cwd),
            theme.foreground.opacity(0.9),
        ))
        .when(!tool.output.trim().is_empty(), |el| {
            el.child(
                block(head(&tool.output, EXPANDED_LINES), output_color(tool, cx))
                    .border_t_1()
                    .border_color(theme.border.opacity(0.55)),
            )
        })
        .children(tool.images.iter().enumerate().map(|(ix, image)| {
            super::rows::clickable_image(
                ("read-result-image", ix),
                rcx.click_image(image),
                img(image.clone())
                    .debug_selector(move || format!("read-result-image-{ix}"))
                    .max_w_full()
                    .max_h(rpx(360.))
                    .object_fit(ObjectFit::Contain),
            )
        }))
        .children(footer(facts, cx))
        .into_any_element()
}

fn read_facts(tool: &ToolRow, cx: &App) -> Vec<(String, Hsla)> {
    let truncation = &tool.details()["truncation"];
    if truncation["truncated"] != true {
        return Vec::new();
    }
    vec![(
        truncation_note(truncation, true),
        cx.theme().warning_foreground,
    )]
}

fn render_edit(tool: &ToolRow, rcx: &RowContext, cx: &App) -> AnyElement {
    let (lines, (added, removed)) = worklog::edit_preview(tool);
    let path = worklog::preview(tool, &rcx.cwd);
    let applied = tool.details()["diff"].is_string();
    detail_box(cx)
        .child(render_edit_header(path, added, removed, cx))
        .child(diffview::render_lines(
            &lines,
            rcx.split_diff,
            Some(EXPANDED_LINES),
            cx,
        ))
        .when(tool.status == ToolStatus::Error, |el| {
            el.child(block(head(&tool.output, 8), tokens::error(cx)))
        })
        .when(!applied && tool.status != ToolStatus::Error, |el| {
            el.children(footer(
                vec![(
                    "Proposed change (not applied yet)".into(),
                    tokens::muted_text(cx),
                )],
                cx,
            ))
        })
        .into_any_element()
}

fn render_edit_header(path: String, added: usize, removed: usize, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .px_2()
        .py_1()
        .gap_2()
        .border_b_1()
        .border_color(theme.border.opacity(0.55))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.foreground.opacity(0.9))
                .child(path),
        )
        .child(
            div()
                .text_color(theme.success_foreground)
                .child(format!("+{added}")),
        )
        .child(
            div()
                .text_color(theme.danger_foreground)
                .child(format!("−{removed}")),
        )
}

fn render_write(tool: &ToolRow, rcx: &RowContext, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let path = worklog::preview(tool, &rcx.cwd);
    let (shown, hidden) = worklog::write_preview(tool, EXPANDED_LINES);
    detail_box(cx)
        .child(
            h_flex()
                .px_2()
                .py_1()
                .gap_2()
                .border_b_1()
                .border_color(theme.border.opacity(0.55))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.foreground.opacity(0.9))
                        .child(path),
                )
                .child(
                    div()
                        .text_color(tokens::muted_text(cx))
                        .child(worklog::plural(shown.len() + hidden, "line")),
                ),
        )
        .child(diffview::render_unified(&shown, hidden, cx))
        .when(tool.status == ToolStatus::Error, |el| {
            el.child(block(head(&tool.output, 8), tokens::error(cx)))
        })
        .into_any_element()
}

fn render_questions(tool: &ToolRow, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let questions = tool.args["questions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    detail_box(cx)
        .font_family(theme.font_family.clone())
        .text_xs()
        .line_height(rpx(18.))
        .children(
            questions
                .iter()
                .enumerate()
                .map(|(ix, q)| render_question_answer(tool, ix, q, cx)),
        )
        .into_any_element()
}

fn render_question_answer(tool: &ToolRow, ix: usize, q: &serde_json::Value, cx: &App) -> Div {
    let theme = cx.theme();
    let question = q["question"].as_str().unwrap_or_default();
    let (answer, color) = question_answer_line(tool, question, cx);
    v_flex()
        .px_2()
        .py_1p5()
        .when(ix > 0, |el| {
            el.border_t_1().border_color(theme.border.opacity(0.55))
        })
        .when_some(q["header"].as_str(), |el, header| {
            el.child(
                div()
                    .text_size(rems(0.75))
                    .text_color(tokens::muted_text(cx))
                    .child(header.to_owned()),
            )
        })
        .child(
            div()
                .text_color(theme.foreground.opacity(0.9))
                .child(question.to_owned()),
        )
        .child(
            div()
                .debug_selector(move || format!("question-answer-{ix}"))
                .text_color(color)
                .child(answer),
        )
}

fn question_answer_line(tool: &ToolRow, question: &str, cx: &App) -> (String, Hsla) {
    if let Some(answer) = tool.details()["answers"][question].as_str() {
        let by = if tool.details()["answeredBy"] == "supervisor" {
            " (Supervisor)"
        } else {
            ""
        };
        return (format!("→ {answer}{by}"), cx.theme().foreground);
    }
    if tool.details()["queued"] == true {
        return ("Queued".into(), tokens::awaiting_input(cx));
    }
    if matches!(tool.status, ToolStatus::Pending | ToolStatus::Running) {
        return ("Waiting for an answer".into(), tokens::awaiting_input(cx));
    }
    let label = if tool.details()["cancelled"] == true {
        "Cancelled"
    } else {
        "No answer"
    };
    (label.into(), tokens::muted_text(cx))
}

fn render_spawn(tool: &ToolRow, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let args = &tool.args;
    let facts: Vec<String> = [
        ("type", args["agentType"].as_str()),
        ("context", args["context"].as_str()),
        ("parent", args["parentId"].as_str()),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.map(|v| format!("{label} {v}")))
    .collect();
    let prompt = args["prompt"].as_str().unwrap_or_default();
    detail_box(cx)
        .when(!facts.is_empty(), |el| {
            el.child(block(facts.join(" · "), tokens::muted_text(cx)))
        })
        .child(
            block(head(prompt, EXPANDED_LINES), theme.foreground.opacity(0.85))
                .font_family(theme.font_family.clone())
                .text_xs()
                .line_height(rpx(18.))
                .border_t_1()
                .border_color(theme.border.opacity(0.55)),
        )
        .when(!tool.output.trim().is_empty(), |el| {
            el.child(
                block(head(&tool.output, EXPANDED_LINES), output_color(tool, cx))
                    .border_t_1()
                    .border_color(theme.border.opacity(0.55)),
            )
        })
        .into_any_element()
}

/// The full input (`code` such as pyrun's, else the arguments as JSON), then the output.
fn render_generic(tool: &ToolRow, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let input = tool.generic_input().unwrap_or_default();
    detail_box(cx)
        .when(!input.is_empty(), |el| {
            el.child(block(
                head(input, EXPANDED_LINES),
                theme.foreground.opacity(0.85),
            ))
        })
        .when(!tool.output.trim().is_empty(), |el| {
            el.child(
                block(head(&tool.output, EXPANDED_LINES), output_color(tool, cx))
                    .when(!input.is_empty(), |el| {
                        el.border_t_1().border_color(theme.border.opacity(0.55))
                    }),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{bash_truncation_note, head, tail};
    use serde_json::json;

    #[gpui_kit::test]
    fn completed_nonblocking_question_card_reports_the_queue_receipt(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let mut tool = super::ToolRow {
            status: super::ToolStatus::Done,
            details: Some(
                json!({"blocking":false,"queued":true,"answers":{},"cancelled":false}).into(),
            ),
            ..Default::default()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            let label = |tool: &super::ToolRow| super::question_answer_line(tool, "Build?", cx).0;
            assert_eq!(label(&tool), "Queued");
            tool.details =
                Some(json!({"answers":{"Build?":"Release"},"answeredBy":"supervisor"}).into());
            assert_eq!(label(&tool), "→ Release (Supervisor)");
            tool.details = Some(json!({"cancelled":true}).into());
            assert_eq!(label(&tool), "Cancelled");
        });
    }

    fn build_question_call(id: &str, question: &str) -> serde_json::Value {
        let arguments = json!({"blocking":false,"questions":[{"question":question}]});
        json!({"role":"assistant","content":[{"type":"toolCall","name":"ask_questions","id":id,"arguments":arguments}]})
    }

    #[gpui_kit::test]
    fn expanded_question_shows_the_matching_inbox_reply_live_and_after_restore(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::app::tests::{draw, open_chat};
        use crate::transcript::Row;
        use gpui_kit::VisualTestContext;
        let question = "How should I handle that session?";
        let answer =
            "Preserve all four (Recommended) (Supervisor: Do not proceed without all four.)";
        let receipt = |id| {
            json!({"role":"toolResult","toolCallId":id,"toolName":"ask_questions","content":[],
            "details":{"queued":true,"requestId":id,"answers":{}}})
        };
        let reply = |sender, source, id| {
            json!({"role":"user","inputSource":source,"content":[{"type":"text","text":format!(
            "From:\n- agent: {sender}\n\nMessage:\nSupervisor answered questions (request {id}):\n- {question} → {answer}")}]})
        };
        let mut messages = vec![
            build_question_call("r1", question),
            receipt("r1"),
            build_question_call("r2", question),
            receipt("r2"),
            reply("main", "interactive", "r1"),
            reply("child", "extension", "r1"),
        ];
        let delivered = reply("main", "extension", "r2");
        let (window, chat) = open_chat(cx);
        chat.update(cx, |chat, cx| {
            for msg in &messages {
                chat.apply_rpc(json!({"type":"message_end","message":msg}), cx);
            }
            cx.notify();
        });
        draw(cx, window);
        let mut visual = VisualTestContext::from_window(window, cx);
        let at = visual
            .debug_bounds("work-entry-1")
            .expect("second question")
            .center();
        visual.simulate_click(at, Default::default());
        let labels = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |chat, cx| {
                chat.session
                    .main
                    .rows()
                    .iter()
                    .filter_map(|r| match r {
                        Row::Tool(t) => Some(super::question_answer_line(t, question, cx).0),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
        };
        draw(&mut visual, window);
        assert!(visual.debug_bounds("question-answer-0").is_some());
        assert_eq!(labels(&mut visual), ["Queued", "Queued"]);
        messages.push(delivered.clone());
        messages.push(receipt("r2"));
        let expected = ["Queued".to_owned(), format!("→ {answer}")];
        for event in [
            json!({"type":"message_start","message":delivered}),
            json!({"type":"message_end","message":delivered}),
            json!({"type":"message_end","message":receipt("r2")}),
            json!({"type":"response","command":"get_messages","success":true,"data":{"messages":messages}}),
        ] {
            chat.update(&mut visual, |chat, cx| {
                chat.apply_rpc(event, cx);
                cx.notify();
            });
            draw(&mut visual, window);
            assert!(visual.debug_bounds("question-answer-0").is_some());
            assert_eq!(labels(&mut visual), expected);
        }
    }

    #[test]
    fn bash_truncation_note_uses_only_the_counts_pi_reports() {
        for (details, expected) in [
            (json!({"truncated":true}), Some("Output truncated")),
            (json!({"truncated":false}), None),
            (
                json!({"truncation":{"truncated":true}}),
                Some("Output truncated"),
            ),
            (
                json!({"truncation":{"truncated":true,"truncatedBy":"lines","outputLines":1}}),
                Some("Truncated: 1 line shown"),
            ),
            (
                json!({"truncation":{"truncated":true,"truncatedBy":"lines","outputLines":20,"totalLines":25}}),
                Some("Truncated: showing 20 of 25 lines"),
            ),
            (
                json!({"truncation":{"truncated":true,"truncatedBy":"bytes","outputLines":3}}),
                Some("Truncated: 3 lines shown"),
            ),
        ] {
            assert_eq!(bash_truncation_note(&details).as_deref(), expected);
        }
    }

    #[test]
    fn read_truncation_uses_only_numeric_counts() {
        for (fields, expected) in [
            (json!({"truncated":true}), "Output truncated"),
            (
                json!({"outputLines":null,"totalLines":3}),
                "Output truncated",
            ),
            (
                json!({"outputLines":2,"totalLines":"unknown"}),
                "Truncated: 2 lines shown",
            ),
            (
                json!({"outputLines":2,"totalLines":3}),
                "Truncated: showing 2 of 3 lines",
            ),
        ] {
            assert_eq!(super::truncation_note(&fields, true), expected);
        }
    }

    #[test]
    fn tool_previews_preserve_empty_lines_and_normalize_crlf() {
        let output = "one\r\n\r\n\r\n三\tiv\r\n \r\n";
        assert_eq!(head(output, 2), "one\n\n… 2 more lines");
        assert_eq!(tail(output, 2), "… 2 earlier lines\n\n三    iv");
        assert_eq!(head(output, 4), "one\n\n\n三    iv");
        assert_eq!(tail(output, 4), head(output, 4));
        assert_eq!(tail("", 5), "");
    }

    #[test]
    fn head_and_tail_count_the_lines_left_out() {
        let text = (1..=8)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(head(&text, 3), "1\n2\n3\n… 5 more lines");
        assert_eq!(tail(&text, 3), "… 5 earlier lines\n6\n7\n8");
        assert_eq!(head("first\nsecond", 1), "first\n… 1 more line");
        assert_eq!(tail("first\nsecond", 1), "… 1 earlier line\nsecond");
        assert_eq!(tail("a\n\tb\n", 5), "a\n    b");
    }
}
