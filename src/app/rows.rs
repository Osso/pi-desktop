//! Transcript rows: user messages, markdown replies, thinking, notices and
//! one-line tool calls whose output expands on click.

use std::collections::HashSet;

use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::ChatView;
use crate::transcript::{Row, Splice, ToolRow, ToolStatus};

/// Output lines shown for an expanded or failed tool call.
const TOOL_OUTPUT_TAIL_LINES: usize = 12;
/// Output lines shown while a tool call runs.
const RUNNING_OUTPUT_LINES: usize = 3;

impl ChatView {
    /// Show or hide the output of the tool call in row `ix`.
    fn toggle_tool(&mut self, ix: usize, id: &str, cx: &mut Context<Self>) {
        if !self.expanded_tools.remove(id) {
            self.expanded_tools.insert(id.to_owned());
        }
        // Re-measure the row.
        self.sync_rows(
            vec![Splice {
                range: ix..ix + 1,
                count: 1,
            }],
            cx,
        );
        cx.notify();
    }
}

/// Everything a transcript row needs to render, cloned into the scroller's row builder.
pub(super) struct RowContext {
    pub view: WeakEntity<ChatView>,
    pub expanded: HashSet<String>,
}

pub(super) fn render_row(
    ix: usize,
    row: &Row,
    markdown: Option<&Entity<TextViewState>>,
    rcx: &RowContext,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    match row {
        Row::User(text) => div()
            .px_3()
            .py_1p5()
            .rounded_md()
            .bg(theme.secondary)
            .child(text.clone())
            .into_any_element(),
        Row::Text(text) => match markdown {
            Some(md) => TextView::new(md).selectable(true).into_any_element(),
            None => div().child(text.clone()).into_any_element(),
        },
        Row::Thinking(text) => div()
            .text_sm()
            .italic()
            .text_color(theme.muted_foreground)
            .child(text.clone())
            .into_any_element(),
        // The turn's end is visible from the composer; its card only took space.
        Row::Tool(tool) if tool.name == "end_turn" && tool.status != ToolStatus::Error => {
            div().into_any_element()
        }
        Row::Tool(tool) => render_tool(ix, tool, rcx, cx),
        Row::Notice { text, error } => div()
            .text_sm()
            .text_color(if *error {
                theme.danger
            } else {
                theme.muted_foreground
            })
            .child(text.clone())
            .into_any_element(),
    }
}

fn render_tool(ix: usize, tool: &ToolRow, rcx: &RowContext, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (mark, color) = match tool.status {
        ToolStatus::Pending => ("○", theme.muted_foreground),
        ToolStatus::Running => ("◐", theme.warning),
        ToolStatus::Done => ("●", theme.success),
        ToolStatus::Error => ("✕", theme.danger),
    };
    let line_count = tool.output.trim_end().lines().count();
    let expanded = rcx.expanded.contains(&tool.id);
    let shown_lines = match tool.status {
        _ if expanded => TOOL_OUTPUT_TAIL_LINES,
        ToolStatus::Error => TOOL_OUTPUT_TAIL_LINES,
        ToolStatus::Running => RUNNING_OUTPUT_LINES,
        _ => 0,
    };
    let hint = match (line_count, expanded) {
        (0, _) => String::new(),
        (_, true) => "▾".to_owned(),
        (1, false) => "▸ 1 line".to_owned(),
        (n, false) => format!("▸ {n} lines"),
    };
    let view = rcx.view.clone();
    let id = tool.id.clone();
    v_flex()
        .id(("tool", ix))
        .text_sm()
        .when(line_count > 0, |el| {
            el.cursor_pointer().on_click(move |_, _, cx| {
                if let Err(err) = view.update(cx, |this, cx| this.toggle_tool(ix, &id, cx)) {
                    log::warn!("toggle tool output: {err}");
                }
            })
        })
        .child(
            h_flex()
                .gap_2()
                .child(div().flex_none().text_color(color).child(mark))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tool.name.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(tool.summary.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(hint),
                ),
        )
        .when(shown_lines > 0 && line_count > 0, |el| {
            el.child(
                div()
                    .mt_1()
                    .ml(px(5.))
                    .pl_3()
                    .border_l_1()
                    .border_color(theme.border)
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(output_tail(&tool.output, shown_lines)),
            )
        })
        .into_any_element()
}

/// The last `keep` lines of tool output, with a count of the hidden ones.
fn output_tail(output: &str, keep: usize) -> String {
    let lines: Vec<&str> = output.trim_end().lines().collect();
    let hidden = lines.len().saturating_sub(keep);
    let tail = lines[hidden..].join("\n");
    if hidden == 0 {
        tail
    } else {
        format!("… {hidden} more lines\n{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::output_tail;

    #[test]
    fn output_tail_keeps_last_lines_and_counts_hidden() {
        let output = (1..=15)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(
            output_tail(&output, 12),
            "… 3 more lines\n4\n5\n6\n7\n8\n9\n10\n11\n12\n13\n14\n15"
        );
        assert_eq!(output_tail(&output, 3), "… 12 more lines\n13\n14\n15");
        assert_eq!(output_tail("a\nb\n", 12), "a\nb");
    }
}
